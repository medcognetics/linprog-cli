use crate::table::Row;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
/// A bucket represents a unique combination of column:value pairs across
/// some number of columns..
pub struct Bucket {
    columns: Vec<String>,
    values: Vec<Option<String>>,
}

impl Bucket {
    pub fn new(columns: Vec<String>, values: Vec<Option<String>>) -> Self {
        let mut indices: Vec<usize> = (0..columns.len()).collect();
        indices.sort_by_key(|&i| &columns[i]);
        let columns = indices.iter().map(|&i| columns[i].clone()).collect();
        let values = indices.iter().map(|&i| values[i].clone()).collect();
        Self { columns, values }
    }

    pub fn from_row(row: &Row, columns: &[&String]) -> Self {
        let columns = columns
            .iter()
            .map(|col| col.to_string())
            .collect::<Vec<_>>();
        let values = columns
            .iter()
            .map(|col| row.get(col).map(|s| s.to_string()))
            .collect::<Vec<_>>();
        Self::new(columns, values)
    }

    pub fn len(&self) -> usize {
        self.columns.len()
    }

    pub fn columns(&self) -> &Vec<String> {
        &self.columns
    }

    pub fn values(&self) -> &Vec<Option<String>> {
        &self.values
    }

    pub fn has_null(&self) -> bool {
        self.values.iter().any(|v| v.is_none())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Option<String>)> {
        self.columns.iter().zip(self.values.iter())
    }

    /// Get the value associated with a column
    pub fn get(&self, column: &str) -> Option<&str> {
        let idx = self.columns.iter().position(|c| c == column);
        if let Some(idx) = idx {
            self.values[idx].as_ref().map(|s| s.as_str())
        } else {
            None
        }
    }
}

impl Default for Bucket {
    fn default() -> Self {
        Self {
            columns: vec![],
            values: vec![],
        }
    }
}

impl From<&Vec<(String, Option<String>)>> for Bucket {
    fn from(value: &Vec<(String, Option<String>)>) -> Self {
        let columns = value.iter().map(|(col, _)| col.clone()).collect();
        let values = value.iter().map(|(_, val)| val.clone()).collect();
        Self::new(columns, values)
    }
}

impl From<Vec<(String, Option<String>)>> for Bucket {
    fn from(value: Vec<(String, Option<String>)>) -> Self {
        Bucket::from(&value)
    }
}

impl From<&Vec<(String, String)>> for Bucket {
    fn from(value: &Vec<(String, String)>) -> Self {
        let columns = value.iter().map(|(col, _)| col.clone()).collect();
        let values = value.iter().map(|(_, val)| Some(val.clone())).collect();
        Self::new(columns, values)
    }
}

impl From<Vec<(String, String)>> for Bucket {
    fn from(value: Vec<(String, String)>) -> Self {
        Bucket::from(&value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn test_new() {
        let columns = vec!["a".to_string(), "b".to_string()];
        let values = vec![Some("1".to_string()), Some("2".to_string())];
        let bucket = Bucket::new(columns.clone(), values.clone());

        assert_eq!(bucket.columns(), &columns);
        assert_eq!(bucket.values(), &values);
    }

    #[test]
    fn test_len() {
        let bucket = Bucket::new(
            vec!["a".to_string(), "b".to_string()],
            vec![Some("1".to_string()), Some("2".to_string())],
        );
        assert_eq!(bucket.len(), 2);
    }

    #[rstest]
    #[case(vec![None], true)]
    #[case(vec![Some("1".to_string())], false)]
    #[case(vec![Some("1".to_string()), None], true)]
    fn test_has_null(#[case] values: Vec<Option<String>>, #[case] expected: bool) {
        let columns = vec!["a".to_string(); values.len()];
        let bucket = Bucket::new(columns, values);
        assert_eq!(bucket.has_null(), expected);
    }

    #[test]
    fn test_iter() {
        let columns = vec!["a".to_string(), "b".to_string()];
        let values = vec![Some("1".to_string()), Some("2".to_string())];
        let bucket = Bucket::new(columns.clone(), values.clone());

        let collected: Vec<_> = bucket.iter().collect();
        assert_eq!(collected.len(), 2);
        assert_eq!(collected[0], (&columns[0], &values[0]));
        assert_eq!(collected[1], (&columns[1], &values[1]));
    }

    #[test]
    fn test_from_tuple_vec_with_options() {
        let input = vec![
            ("a".to_string(), Some("1".to_string())),
            ("b".to_string(), None),
        ];
        let bucket = Bucket::from(input);

        assert_eq!(bucket.columns(), &vec!["a".to_string(), "b".to_string()]);
        assert_eq!(bucket.values(), &vec![Some("1".to_string()), None]);
    }

    #[test]
    fn test_from_tuple_vec() {
        let input = vec![
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "2".to_string()),
        ];
        let bucket = Bucket::from(input);

        assert_eq!(bucket.columns(), &vec!["a".to_string(), "b".to_string()]);
        assert_eq!(
            bucket.values(),
            &vec![Some("1".to_string()), Some("2".to_string())]
        );
    }

    #[test]
    fn test_columns_are_sorted() {
        let input = vec![
            ("b".to_string(), "2".to_string()),
            ("a".to_string(), "1".to_string()),
            ("c".to_string(), "3".to_string()),
        ];
        let bucket = Bucket::from(input);

        let columns = bucket.columns();
        assert_eq!(
            columns,
            &vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );

        // Verify values match the sorted column order
        assert_eq!(
            bucket.values(),
            &vec![
                Some("1".to_string()),
                Some("2".to_string()),
                Some("3".to_string())
            ]
        );
    }
}
