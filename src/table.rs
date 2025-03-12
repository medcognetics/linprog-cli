use crate::bucket::Bucket;
use arrow::{
    array::cast::AsArray,
    array::{Array, StringArray},
    datatypes::{
        Date32Type, Date64Type, Float64Type, Int64Type, TimestampMicrosecondType, UInt64Type,
    },
    error::ArrowError,
};
use good_lp::{variable, ProblemVariables, Variable};
use parquet::arrow::arrow_reader::ParquetRecordBatchReader;
use parquet::errors::ParquetError;
use snafu::{ResultExt, Snafu};
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs::File;
use std::hash::Hash;
use std::path::{Path, PathBuf};

const BATCH_SIZE: usize = 1000;

#[derive(Debug, Snafu)]
pub enum ReadError {
    #[snafu(display("Invalid Parquet path: {}", path.display()))]
    InvalidPath { path: PathBuf },

    #[snafu(display("Missing index column: {}, available columns: {}", index_column, available_columns.join(", ")))]
    MissingIndexColumn {
        index_column: String,
        available_columns: Vec<String>,
    },

    #[snafu(display("Unsupported type: {}", data_type))]
    UnsupportedType { data_type: String },

    #[snafu(display("IO error: {:?}", source))]
    IOError {
        #[snafu(source(from(std::io::Error, Box::new)))]
        source: Box<std::io::Error>,
    },

    #[snafu(display("Arrow error: {:?}", source))]
    ArrowError {
        #[snafu(source(from(ArrowError, Box::new)))]
        source: Box<ArrowError>,
    },

    #[snafu(display("Parquet error: {:?}", source))]
    ParquetError {
        #[snafu(source(from(ParquetError, Box::new)))]
        source: Box<ParquetError>,
    },
}

#[derive(Debug, Clone, Eq)]
/// Defines a row of a table, including an index and a set of column names with their values.
pub struct Row {
    index: String,
    values: HashMap<String, Option<String>>,
}

impl Row {
    pub fn new(index: String, values: HashMap<String, Option<String>>) -> Self {
        Self { index, values }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).and_then(|value| value.as_deref())
    }

    pub fn num_columns(&self) -> usize {
        self.values.len()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    pub fn insert(&mut self, key: String, value: Option<String>) {
        self.values.insert(key, value);
    }

    pub fn has_value(&self, key: &str) -> bool {
        self.values.get(key).map_or(false, |value| value.is_some())
    }

    pub fn index(&self) -> &str {
        &self.index
    }

    pub fn is_part_of_bucket(&self, bucket: &Bucket) -> bool {
        bucket
            .iter()
            .all(|(col, val)| self.get(col) == val.as_deref())
    }

    pub fn to_bucket(&self, columns: &[&String]) -> Bucket {
        let values = columns
            .iter()
            .map(|col| self.get(col).map(|s| s.to_string()))
            .collect();
        Bucket::new(columns.iter().map(|col| col.to_string()).collect(), values)
    }
}

impl Hash for Row {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

impl Ord for Row {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.index.cmp(&other.index)
    }
}

impl PartialOrd for Row {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

/// Implements a table of rows, where each row has a unique index.
pub struct Table {
    rows: HashMap<String, Row>,
}

impl Table {
    pub fn new(rows: &mut [Row]) -> Self {
        // Ensure all rows have the same set of columns, filling in missing values with None
        let column_names: HashSet<_> = rows
            .iter()
            .flat_map(|row| row.values.keys().cloned())
            .collect();
        let rows = rows
            .iter()
            .map(|row| {
                let mut row = row.clone();
                for key in &column_names {
                    if !row.values.contains_key(key.as_str()) {
                        row.values.insert(key.to_string(), None);
                    }
                }
                (row.index.clone(), row)
            })
            .collect::<HashMap<_, _>>();

        Self { rows }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn num_columns(&self) -> usize {
        self.rows.values().next().map_or(0, |row| row.num_columns())
    }

    pub fn get(&self, index: &str) -> Option<&Row> {
        self.rows.get(index)
    }

    /// Returns a view of the table containing only rows that match all conditions.
    /// Each condition is a (column, value) pair where the row must have that exact value in that column.
    ///
    /// # Arguments
    /// * `conditions` - Slice of (column, value) pairs that must all match
    ///
    /// # Returns
    /// A vector of references to matching rows
    pub fn subset<'a>(&'a self, conditions: &[(&str, &str)]) -> Vec<&'a Row> {
        self.rows
            .values()
            .filter(|row| {
                conditions
                    .iter()
                    .all(|(col, val)| row.get(col) == Some(*val))
            })
            .collect()
    }

    /// Returns an iterator over all rows in the table
    pub fn iter(&self) -> impl Iterator<Item = &Row> {
        self.rows.values()
    }

    /// Returns an iterator over all rows in the table, sorted by index
    pub fn sorted_iter(&self) -> impl Iterator<Item = &Row> {
        let mut indices: Vec<_> = self.rows.keys().collect();
        indices.sort();
        indices
            .into_iter()
            .map(|index| self.rows.get(index).unwrap())
    }

    /// Returns an iterator over all indices in the table, sorted by index
    pub fn sorted_indices(&self) -> impl Iterator<Item = &String> {
        let mut indices: Vec<_> = self.rows.keys().collect();
        indices.sort();
        indices.into_iter()
    }

    pub fn bucket_size(&self, bucket: &Bucket) -> usize {
        self.rows
            .values()
            .filter(|row| row.is_part_of_bucket(bucket))
            .count()
    }

    /// Assigns rows to variables based on the constraints.
    /// Given a set of constrained columns and the values those columns can take,
    /// a variable assignment is created for each unique combination of values across all
    /// constrained columns.
    ///
    /// For example, if we have:
    /// - Row 1: col1=val1, col2=val2
    /// - Row 2: col1=val1, col2=val1
    /// - Row 3: col1=val2, col2=val1
    ///
    /// Then the variables created would be:
    /// {
    ///     (col1=val1, col2=val2): v1,
    ///     (col1=val1, col2=val1): v2,
    ///     (col1=val2, col2=val1): v3,
    /// }
    ///
    /// Note that (col1=val2, col2=val2) would not get a variable since that combination
    /// never appears in the data.
    pub fn create_variables(
        &self,
        container: &mut ProblemVariables,
        constrained_columns: &[&String],
    ) -> HashMap<Bucket, Variable> {
        let mut variables = HashMap::new();

        // Find all unique combinations of values that actually appear in the data
        let mut unique_combinations = HashSet::new();
        for row in self.rows.values() {
            let combination = constrained_columns
                .iter()
                .map(|&col| {
                    let value = row.get(col).map(|s| s.to_string());
                    (col.clone(), value)
                })
                .collect::<Vec<_>>();
            unique_combinations.insert(combination);
        }

        // Create a variable for each unique combination
        for combination in unique_combinations {
            let name = combination
                .iter()
                .map(|(col, val)| format!("{}={}", col, val.clone().unwrap_or("null".to_string())))
                .collect::<Vec<_>>()
                .join(",");
            let var = container.add(variable().min(0.0).max(1.0).name(name).initial(0.0));
            variables.insert(Bucket::from(combination), var);
        }

        variables
    }

    /// Returns a view of the table containing only rows that match the predicate
    ///
    /// # Arguments
    /// * `predicate` - Function that takes a row reference and returns true if it should be included
    ///
    /// # Returns
    /// A vector of references to matching rows
    pub fn filter<F>(&self, predicate: F) -> Vec<&Row>
    where
        F: Fn(&Row) -> bool,
    {
        self.rows.values().filter(|row| predicate(row)).collect()
    }

    /// Creates a Table from a Parquet file, reading only the specified columns.
    /// The index_column must be one of the specified columns.
    ///
    /// # Arguments
    /// * `path` - Path to the Parquet file
    /// * `columns` - Columns to read from the file
    /// * `index_column` - Column to use as the row index
    ///
    /// # Returns
    /// A Result containing either the Table or a ReadError
    pub fn try_from_parquet<P: AsRef<Path>>(
        path: P,
        columns: &[&str],
        index_column: &str,
    ) -> Result<Self, ReadError> {
        let path = path.as_ref();
        if !path.is_file() {
            return Err(ReadError::InvalidPath {
                path: path.to_path_buf(),
            });
        }

        let file = File::open(path).context(IOSnafu)?;
        let reader = ParquetRecordBatchReader::try_new(file, BATCH_SIZE).context(ParquetSnafu)?;
        let mut rows = Vec::new();

        for batch in reader {
            let batch = batch.context(ArrowSnafu)?;

            // Get index column array and convert to strings
            let index_array =
                batch
                    .column_by_name(index_column)
                    .ok_or_else(|| ReadError::ArrowError {
                        source: Box::new(ArrowError::InvalidArgumentError(format!(
                            "Column {} not found",
                            index_column
                        ))),
                    })?;
            let index_strings = array_to_strings(index_array)?;

            // Convert all column arrays to strings
            let mut column_values: HashMap<&str, Vec<Option<String>>> = HashMap::new();
            for &col in columns {
                let array = batch
                    .column_by_name(col)
                    .ok_or_else(|| ReadError::ArrowError {
                        source: Box::new(ArrowError::InvalidArgumentError(format!(
                            "Column {} not found",
                            col
                        ))),
                    })?;
                column_values.insert(col, array_to_strings(array)?);
            }

            // Process each row
            for row_idx in 0..batch.num_rows() {
                let index = index_strings[row_idx]
                    .as_ref()
                    .ok_or_else(|| ReadError::ArrowError {
                        source: Box::new(ArrowError::InvalidArgumentError(
                            "Index column contains null values".to_string(),
                        )),
                    })?
                    .to_string();

                let mut values = HashMap::new();
                for (&col, values_vec) in &column_values {
                    values.insert(col.to_string(), values_vec[row_idx].clone());
                }

                rows.push(Row::new(index, values));
            }
        }

        Ok(Table::new(&mut rows))
    }

    /// Generates a summary report for specified columns showing value counts and percentages.
    ///
    /// # Arguments
    /// * `columns` - List of column names to summarize
    ///
    /// # Returns
    /// A formatted string containing value counts and percentages for each column
    pub fn summarize(&self, columns: &[&str]) -> String {
        let mut summary = String::new();
        let total_rows = self.len() as f64;

        for &column in columns {
            // Count occurrences of each value
            let mut value_counts: HashMap<Option<&str>, usize> = HashMap::new();
            for row in self.rows.values() {
                let value = row.get(column);
                *value_counts.entry(value).or_insert(0) += 1;
            }

            // Sort values for consistent output
            let mut values: Vec<_> = value_counts.iter().collect();
            values.sort_by(|a, b| match (a.0, b.0) {
                (Some(a_val), Some(b_val)) => a_val.cmp(b_val),
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, None) => std::cmp::Ordering::Equal,
            });

            // Format the summary for this column
            summary.push_str(&format!("\nSummary for \"{}\":\n", column));
            for (value, count) in values {
                let percentage = (*count as f64 / total_rows) * 100.0;
                let value_str = value.unwrap_or("NULL");
                summary.push_str(&format!(
                    "  {} - {} ({:.1}%)\n",
                    value_str, count, percentage
                ));
            }
        }

        summary
    }
}

/// Converts any Arrow array to a vector of Option<String>
fn array_to_strings(array: &dyn Array) -> Result<Vec<Option<String>>, ReadError> {
    match array.data_type() {
        arrow::datatypes::DataType::Utf8 => Ok(array
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap()
            .iter()
            .map(|x| x.map(|s| s.to_string()))
            .collect()),
        arrow::datatypes::DataType::Boolean => Ok(array
            .as_boolean()
            .iter()
            .map(|x| x.map(|b| b.to_string()))
            .collect()),
        arrow::datatypes::DataType::Float64 => Ok(array
            .as_primitive::<Float64Type>()
            .iter()
            .map(|x| x.map(|f| f.to_string()))
            .collect()),
        arrow::datatypes::DataType::Int64 => Ok(array
            .as_primitive::<Int64Type>()
            .iter()
            .map(|x| x.map(|i| i.to_string()))
            .collect()),
        arrow::datatypes::DataType::UInt64 => Ok(array
            .as_primitive::<UInt64Type>()
            .iter()
            .map(|x| x.map(|u| u.to_string()))
            .collect()),
        arrow::datatypes::DataType::Date32 => Ok(array
            .as_primitive::<Date32Type>()
            .iter()
            .map(|x| x.map(|d| d.to_string()))
            .collect()),
        arrow::datatypes::DataType::Date64 => Ok(array
            .as_primitive::<Date64Type>()
            .iter()
            .map(|x| x.map(|d| d.to_string()))
            .collect()),
        arrow::datatypes::DataType::Timestamp(arrow::datatypes::TimeUnit::Microsecond, _) => {
            Ok(array
                .as_primitive::<TimestampMicrosecondType>()
                .iter()
                .map(|x| x.map(|t| t.to_string()))
                .collect())
        }
        _ => Err(ReadError::UnsupportedType {
            data_type: array.data_type().to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use arrow::array::ArrayRef;
    use arrow::record_batch::RecordBatch;
    use arrow::{
        array::{
            BooleanArray, Date32Array, Date64Array, Float64Array, Int64Array, StringArray,
            TimestampMicrosecondArray, UInt64Array,
        },
        datatypes::Int64Type,
    };
    use good_lp::variables;
    use rstest::rstest;
    use std::sync::Arc;

    #[test]
    fn test_row_creation_and_access() {
        let mut values = HashMap::new();
        values.insert("col1".to_string(), Some("value1".to_string()));
        values.insert("col2".to_string(), None);

        let row = Row::new("index1".to_string(), values);

        assert_eq!(row.get("col1"), Some("value1"));
        assert_eq!(row.get("col2"), None);
        assert_eq!(row.get("non_existent"), None);
        assert_eq!(row.num_columns(), 2);
    }

    #[test]
    fn test_row_contains_and_has_value() {
        let mut values = HashMap::new();
        values.insert("col1".to_string(), Some("value1".to_string()));
        values.insert("col2".to_string(), None);

        let row = Row::new("index1".to_string(), values);

        assert!(row.contains("col1"));
        assert!(row.contains("col2"));
        assert!(!row.contains("col3"));

        assert!(row.has_value("col1"));
        assert!(!row.has_value("col2"));
        assert!(!row.has_value("col3"));
    }

    #[test]
    fn test_row_insert() {
        let mut values = HashMap::new();
        values.insert("col1".to_string(), Some("value1".to_string()));

        let mut row = Row::new("index1".to_string(), values);

        row.insert("col2".to_string(), Some("value2".to_string()));
        row.insert("col3".to_string(), None);

        assert_eq!(row.get("col2"), Some("value2"));
        assert_eq!(row.get("col3"), None);
        assert_eq!(row.num_columns(), 3);
    }

    #[rstest]
    #[case("index1", "index2", std::cmp::Ordering::Less)]
    #[case("index2", "index1", std::cmp::Ordering::Greater)]
    #[case("index1", "index1", std::cmp::Ordering::Equal)]
    fn test_row_ordering(
        #[case] index1: &str,
        #[case] index2: &str,
        #[case] expected: std::cmp::Ordering,
    ) {
        let values1 = HashMap::new();
        let values2 = HashMap::new();

        let row1 = Row::new(index1.to_string(), values1);
        let row2 = Row::new(index2.to_string(), values2);

        assert_eq!(row1.cmp(&row2), expected);
    }

    #[test]
    fn test_row_equality() {
        let mut values1 = HashMap::new();
        values1.insert("col1".to_string(), Some("value1".to_string()));

        let mut values2 = HashMap::new();
        values2.insert("col1".to_string(), Some("different_value".to_string()));

        let row1 = Row::new("index1".to_string(), values1.clone());
        let row2 = Row::new("index1".to_string(), values2);
        let row3 = Row::new("index2".to_string(), values1);

        // Rows are equal if they have the same index, regardless of values
        assert_eq!(row1, row2);
        assert_ne!(row1, row3);
    }

    #[test]
    fn test_table_subset() {
        let mut rows = vec![
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("value1".to_string()));
                values.insert("col2".to_string(), Some("value2".to_string()));
                Row::new("index1".to_string(), values)
            },
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("value1".to_string()));
                values.insert("col2".to_string(), Some("value3".to_string()));
                Row::new("index2".to_string(), values)
            },
        ];

        let table = Table::new(&mut rows);

        // Test single condition
        let subset = table.subset(&[("col1", "value1")]);
        assert_eq!(subset.len(), 2);

        // Test multiple conditions
        let subset = table.subset(&[("col1", "value1"), ("col2", "value2")]);
        assert_eq!(subset.len(), 1);
        assert_eq!(subset[0].get("col2"), Some("value2"));

        // Test no matches
        let subset = table.subset(&[("col1", "nonexistent")]);
        assert!(subset.is_empty());
    }

    #[test]
    fn test_table_filter() {
        let mut rows = vec![
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("value1".to_string()));
                values.insert("col2".to_string(), Some("value2".to_string()));
                Row::new("index1".to_string(), values)
            },
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("value1".to_string()));
                values.insert("col2".to_string(), Some("value3".to_string()));
                Row::new("index2".to_string(), values)
            },
        ];

        let table = Table::new(&mut rows);

        // Test custom predicate
        let filtered = table.filter(|row| row.get("col2").map_or(false, |v| v.contains("value")));
        assert_eq!(filtered.len(), 2);

        // Test more complex predicate
        let filtered = table.filter(|row| {
            row.get("col2").map_or(false, |v| v == "value2")
                && row.get("col1").map_or(false, |v| v == "value1")
        });
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].get("col2"), Some("value2"));
    }

    #[test]
    fn test_table_try_from_parquet() -> Result<(), Box<dyn std::error::Error>> {
        use arrow::array::ArrayRef;
        use arrow::datatypes::{DataType, Field, Schema};
        use parquet::arrow::ArrowWriter;
        use std::fs::File;
        use tempfile::tempdir;

        // Create a temporary directory and file
        let dir = tempdir()?;
        let file_path = dir.path().join("test.parquet");
        let file = File::create(&file_path)?;

        // Create test data
        let schema = Schema::new(vec![
            Field::new("id", DataType::Utf8, false),
            Field::new("name", DataType::Utf8, true),
            Field::new("value", DataType::Utf8, true),
        ]);

        let id_array: ArrayRef = Arc::new(StringArray::from(vec!["1.2", "2.3", "3.4"]));
        let name_array: ArrayRef = Arc::new(StringArray::from(vec![Some("A"), None, Some("C")]));
        let value_array: ArrayRef =
            Arc::new(StringArray::from(vec![Some("X"), Some("Y"), Some("Z")]));

        let batch = RecordBatch::try_new(
            Arc::new(schema.clone()),
            vec![id_array, name_array, value_array],
        )?;

        // Write test data to parquet file
        let mut writer = ArrowWriter::try_new(file, Arc::new(schema), None)?;
        writer.write(&batch)?;
        writer.close()?;

        // Test loading the parquet file
        let table = Table::try_from_parquet(file_path, &["id", "name", "value"], "id")?;

        // Verify the loaded data
        assert_eq!(table.len(), 3);

        let row1 = table.get("1.2").unwrap();
        assert_eq!(row1.get("name"), Some("A"));
        assert_eq!(row1.get("value"), Some("X"));

        let row2 = table.get("2.3").unwrap();
        assert_eq!(row2.get("name"), None);
        assert_eq!(row2.get("value"), Some("Y"));

        let row3 = table.get("3.4").unwrap();
        assert_eq!(row3.get("name"), Some("C"));
        assert_eq!(row3.get("value"), Some("Z"));

        Ok(())
    }

    #[test]
    fn test_array_to_strings_string() {
        let array: ArrayRef = Arc::new(StringArray::from(vec![Some("hello"), None, Some("world")]));
        let result = array_to_strings(&array).unwrap();
        assert_eq!(
            result,
            vec![Some("hello".to_string()), None, Some("world".to_string())]
        );
    }

    #[test]
    fn test_array_to_strings_boolean() {
        let array: ArrayRef = Arc::new(BooleanArray::from(vec![Some(true), None, Some(false)]));
        let result = array_to_strings(&array).unwrap();
        assert_eq!(
            result,
            vec![Some("true".to_string()), None, Some("false".to_string())]
        );
    }

    #[test]
    fn test_array_to_strings_float64() {
        let array: ArrayRef = Arc::new(Float64Array::from(vec![Some(1.5), None, Some(-2.5)]));
        let result = array_to_strings(&array).unwrap();
        assert_eq!(
            result,
            vec![Some("1.5".to_string()), None, Some("-2.5".to_string())]
        );
    }

    #[test]
    fn test_array_to_strings_int64() {
        let array: ArrayRef = Arc::new(Int64Array::from(vec![Some(1), None, Some(-2)]));
        let result = array_to_strings(&array).unwrap();
        assert_eq!(
            result,
            vec![Some("1".to_string()), None, Some("-2".to_string())]
        );
    }

    #[test]
    fn test_array_to_strings_uint64() {
        let array: ArrayRef = Arc::new(UInt64Array::from(vec![Some(1), None, Some(2)]));
        let result = array_to_strings(&array).unwrap();
        assert_eq!(
            result,
            vec![Some("1".to_string()), None, Some("2".to_string())]
        );
    }

    #[test]
    fn test_array_to_strings_date32() {
        // Date32 represents days since UNIX epoch
        let array: ArrayRef = Arc::new(Date32Array::from(vec![Some(0), None, Some(1)]));
        let result = array_to_strings(&array).unwrap();
        assert_eq!(
            result,
            vec![Some("0".to_string()), None, Some("1".to_string())]
        );
    }

    #[test]
    fn test_array_to_strings_date64() {
        // Date64 represents milliseconds since UNIX epoch
        let array: ArrayRef = Arc::new(Date64Array::from(vec![Some(0), None, Some(86400000)])); // 0 and 1 day in ms
        let result = array_to_strings(&array).unwrap();
        assert_eq!(
            result,
            vec![Some("0".to_string()), None, Some("86400000".to_string())]
        );
    }

    #[test]
    fn test_array_to_strings_timestamp_microsecond() {
        // TimestampMicrosecond represents microseconds since UNIX epoch
        let array: ArrayRef = Arc::new(TimestampMicrosecondArray::from(vec![
            Some(0),
            None,
            Some(1_000_000),
        ])); // 0 and 1 second in μs
        let result = array_to_strings(&array).unwrap();
        assert_eq!(
            result,
            vec![Some("0".to_string()), None, Some("1000000".to_string())]
        );
    }

    #[test]
    fn test_array_to_strings_unsupported_type() {
        // Create a list array which is not supported
        let array: ArrayRef = Arc::new(arrow::array::ListArray::from_iter_primitive::<
            Int64Type,
            _,
            _,
        >([
            Some(vec![Some(1), Some(2)]),
            None,
            Some(vec![Some(3)]),
        ]));
        let result = array_to_strings(&array);
        assert!(result.is_err());
        match result {
            Err(ReadError::UnsupportedType { data_type }) => {
                assert!(data_type.contains("List"));
            }
            _ => panic!("Expected UnsupportedType error"),
        }
    }

    #[test]
    fn test_create_variables() {
        let mut rows = vec![
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("val1".to_string()));
                values.insert("col2".to_string(), Some("val2".to_string()));
                Row::new("1".to_string(), values)
            },
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("val1".to_string()));
                values.insert("col2".to_string(), Some("val1".to_string()));
                Row::new("2".to_string(), values)
            },
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("val2".to_string()));
                values.insert("col2".to_string(), Some("val1".to_string()));
                Row::new("3".to_string(), values)
            },
        ];

        let table = Table::new(&mut rows);
        let constrained = vec!["col1".to_string(), "col2".to_string()];
        let mut container = variables!();
        let variables =
            table.create_variables(&mut container, &constrained.iter().collect::<Vec<_>>());

        // Check we have exactly the combinations that appear in the data
        let expected_combinations = vec![
            vec![
                ("col1".to_string(), Some("val1".to_string())),
                ("col2".to_string(), Some("val2".to_string())),
            ],
            vec![
                ("col1".to_string(), Some("val1".to_string())),
                ("col2".to_string(), Some("val1".to_string())),
            ],
            vec![
                ("col1".to_string(), Some("val2".to_string())),
                ("col2".to_string(), Some("val1".to_string())),
            ],
        ];
        let expected_buckets = expected_combinations
            .iter()
            .map(|c| Bucket::from(c))
            .collect::<Vec<_>>();

        assert_eq!(variables.len(), expected_combinations.len());
        for bucket in expected_buckets {
            assert!(
                variables.contains_key(&bucket),
                "Missing variable for combination: {:?}",
                bucket
            );
        }

        // Check that non-existent combination doesn't have a variable
        let nonexistent = vec![
            ("col1".to_string(), Some("val2".to_string())),
            ("col2".to_string(), Some("val2".to_string())),
        ];
        let bucket = Bucket::from(nonexistent);
        assert!(!variables.contains_key(&bucket));
    }

    #[test]
    fn test_is_part_of_bucket() {
        let mut values = HashMap::new();
        values.insert("col1".to_string(), Some("val1".to_string()));
        values.insert("col2".to_string(), Some("val2".to_string()));
        values.insert("col3".to_string(), None);
        let row = Row::new("index1".to_string(), values);

        // Test empty bucket
        let empty_bucket = Bucket::default();
        assert!(row.is_part_of_bucket(&empty_bucket));

        // Test full match
        let matching_bucket = Bucket::from(vec![
            ("col1".to_string(), Some("val1".to_string())),
            ("col2".to_string(), Some("val2".to_string())),
        ]);
        assert!(row.is_part_of_bucket(&matching_bucket));

        // Test partial match
        let partial_bucket = Bucket::from(vec![("col1".to_string(), Some("val1".to_string()))]);
        assert!(row.is_part_of_bucket(&partial_bucket));

        // Test non-match
        let non_matching_bucket =
            Bucket::from(vec![("col1".to_string(), Some("val2".to_string()))]);
        assert!(!row.is_part_of_bucket(&non_matching_bucket));

        // Test with null value
        let null_bucket = Bucket::from(vec![("col3".to_string(), None)]);
        assert!(row.is_part_of_bucket(&null_bucket));

        // Test with non-existent column
        let missing_col_bucket = Bucket::from(vec![("col4".to_string(), Some("val1".to_string()))]);
        assert!(!row.is_part_of_bucket(&missing_col_bucket));
    }

    #[test]
    fn test_bucket_size() {
        let mut rows = vec![
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("val1".to_string()));
                values.insert("col2".to_string(), Some("val2".to_string()));
                Row::new("1".to_string(), values)
            },
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("val1".to_string()));
                values.insert("col2".to_string(), Some("val1".to_string()));
                Row::new("2".to_string(), values)
            },
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("val1".to_string()));
                values.insert("col2".to_string(), None);
                Row::new("3".to_string(), values)
            },
        ];

        let table = Table::new(&mut rows);

        // Test empty bucket
        let empty_bucket = Bucket::default();
        assert_eq!(table.bucket_size(&empty_bucket), 3);

        // Test single column match
        let single_col_bucket = Bucket::from(vec![("col1".to_string(), Some("val1".to_string()))]);
        assert_eq!(table.bucket_size(&single_col_bucket), 3);

        // Test multiple column match
        let multi_col_bucket = Bucket::from(vec![
            ("col1".to_string(), Some("val1".to_string())),
            ("col2".to_string(), Some("val2".to_string())),
        ]);
        assert_eq!(table.bucket_size(&multi_col_bucket), 1);

        // Test no matches
        let no_match_bucket = Bucket::from(vec![("col1".to_string(), Some("val3".to_string()))]);
        assert_eq!(table.bucket_size(&no_match_bucket), 0);

        // Test with null value
        let null_bucket = Bucket::from(vec![("col2".to_string(), None)]);
        assert_eq!(table.bucket_size(&null_bucket), 1);

        // Test with non-existent column
        let missing_col_bucket = Bucket::from(vec![("col3".to_string(), Some("val1".to_string()))]);
        assert_eq!(table.bucket_size(&missing_col_bucket), 0);
    }

    #[test]
    fn test_summarize() {
        let mut rows = vec![
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("value1".to_string()));
                values.insert("col2".to_string(), Some("value2".to_string()));
                Row::new("1".to_string(), values)
            },
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("value1".to_string()));
                values.insert("col2".to_string(), Some("value1".to_string()));
                Row::new("2".to_string(), values)
            },
            {
                let mut values = HashMap::new();
                values.insert("col1".to_string(), Some("value2".to_string()));
                values.insert("col2".to_string(), Some("value1".to_string()));
                Row::new("3".to_string(), values)
            },
        ];

        let table = Table::new(&mut rows);
        let summary = table.summarize(&["col1", "col2"]);
        let expected = "\nSummary for \"col1\":\n  value1 - 2 (66.7%)\n  value2 - 1 (33.3%)\n\nSummary for \"col2\":\n  value1 - 2 (66.7%)\n  value2 - 1 (33.3%)\n";
        assert_eq!(summary, expected);
    }
}
