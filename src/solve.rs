use crate::bucket::Bucket;
use crate::constraint::{AbsoluteConstraint, Constraint, FractionalConstraint};
use crate::table::{Row, Table};
use good_lp::{
    default_solver, variables, Constraint as GLPConstraint, Expression, ProblemVariables, Solution,
    SolverModel, Variable,
};
use snafu::Snafu;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt;
use std::fmt::Display;

const DEFAULT_NULL_COST: f64 = 1.0;

#[derive(Debug, Snafu)]
pub enum SolveError {
    #[snafu(display("No rows in table"))]
    EmptyTable,
    #[snafu(display("Total {} is less than the number of input rows {}", total, num_rows))]
    InvalidTotal { total: usize, num_rows: usize },
    #[snafu(display("Infeasible problem:\nBucket sizes: {:?}\nFractional constraints: {:?}\nAbsolute constraints: {:?}", bucket_sizes, fractional_constraints, absolute_constraints))]
    Infeasible {
        bucket_sizes: HashMap<Bucket, usize>,
        fractional_constraints: Vec<FractionalConstraint>,
        absolute_constraints: Vec<AbsoluteConstraint>,
    },
}

pub struct Selection<'a> {
    variables: HashMap<Bucket, Variable>,
    rows: Vec<&'a Row>,
    sample_sizes: HashMap<Bucket, usize>,
    fractional_constraints: Vec<FractionalConstraint>,
    absolute_constraints: Vec<AbsoluteConstraint>,
}

impl<'a> Selection<'a> {
    pub fn new(
        variables: HashMap<Bucket, Variable>,
        rows: Vec<&'a Row>,
        sample_sizes: HashMap<Bucket, usize>,
        fractional_constraints: Vec<FractionalConstraint>,
        absolute_constraints: Vec<AbsoluteConstraint>,
    ) -> Self {
        Self {
            variables,
            rows,
            sample_sizes,
            fractional_constraints,
            absolute_constraints,
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn variables(&self) -> &HashMap<Bucket, Variable> {
        &self.variables
    }

    pub fn rows(&self) -> &Vec<&'a Row> {
        &self.rows
    }

    pub fn sample_sizes(&self) -> &HashMap<Bucket, usize> {
        &self.sample_sizes
    }

    pub fn fractional_constraints(&self) -> &Vec<FractionalConstraint> {
        &self.fractional_constraints
    }

    pub fn absolute_constraints(&self) -> &Vec<AbsoluteConstraint> {
        &self.absolute_constraints
    }

    fn count_matching_rows<T: PartialEq + PartialOrd>(
        &self,
        constraint: &impl Constraint<T>,
    ) -> usize {
        self.rows
            .iter()
            .filter(|row| {
                let bucket =
                    row.to_bucket(constraint.columns().keys().collect::<Vec<_>>().as_slice());
                constraint.satisfied_by_bucket(&bucket)
            })
            .count()
    }

    /// Generates a summary report for specified columns showing value counts and percentages
    /// for the selected rows.
    ///
    /// # Arguments
    /// * `columns` - List of column names to summarize
    ///
    /// # Returns
    /// A formatted string containing value counts and percentages for each column
    pub fn summarize(&self, columns: &[&str]) -> String {
        // Convert selected rows into a new table
        let mut rows = self.rows.iter().map(|&row| row.clone()).collect::<Vec<_>>();
        let table = Table::new(&mut rows);
        table.summarize(columns)
    }
}

impl Display for Selection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = String::new();
        s += &format!("Total: {} rows\n", self.len());

        // Report fractional constraints
        if !self.fractional_constraints.is_empty() {
            s += "\nFractional Constraints:\n";
            for constraint in &self.fractional_constraints {
                let matching = self.count_matching_rows(constraint);
                let fraction = matching as f64 / self.len() as f64;

                // Calculate target number of rows based on bounds
                let target_str = match (constraint.lower_bound(), constraint.upper_bound()) {
                    (Some(lower), Some(upper)) if lower == upper => {
                        format!("target: {}", (lower * self.len() as f64).round() as usize)
                    }
                    (Some(lower), Some(upper)) => {
                        format!(
                            "target: {}-{}",
                            (lower * self.len() as f64).round() as usize,
                            (upper * self.len() as f64).round() as usize
                        )
                    }
                    (Some(lower), None) => {
                        format!("target: ≥{}", (lower * self.len() as f64).round() as usize)
                    }
                    (None, Some(upper)) => {
                        format!("target: ≤{}", (upper * self.len() as f64).round() as usize)
                    }
                    (None, None) => String::new(),
                };

                s += &format!(
                    "  {}: {} rows {} (actual: {:.2}%)",
                    constraint,
                    matching,
                    if target_str.is_empty() {
                        String::new()
                    } else {
                        format!("({})", target_str)
                    },
                    (matching as f64 / self.len() as f64) * 100.0
                );

                // Check if constraint is satisfied
                let satisfied = match (constraint.lower_bound(), constraint.upper_bound()) {
                    (Some(lower), Some(upper)) => fraction >= lower && fraction <= upper,
                    (Some(lower), None) => fraction >= lower,
                    (None, Some(upper)) => fraction <= upper,
                    (None, None) => true,
                };
                s += &format!(" [{}]\n", if satisfied { "✓" } else { "✗" });
            }
        }

        // Report absolute constraints
        if !self.absolute_constraints.is_empty() {
            s += "\nAbsolute Constraints:\n";
            for constraint in &self.absolute_constraints {
                let matching = self.count_matching_rows(constraint);
                let target_str = match (constraint.lower_bound(), constraint.upper_bound()) {
                    (Some(lower), Some(upper)) if lower == upper => {
                        format!("target: {}", lower)
                    }
                    (Some(lower), Some(upper)) => {
                        format!("target: {}-{}", lower, upper)
                    }
                    (Some(lower), None) => {
                        format!("target: ≥{}", lower)
                    }
                    (None, Some(upper)) => {
                        format!("target: ≤{}", upper)
                    }
                    (None, None) => String::new(),
                };

                s += &format!(
                    "  {}: {} rows {} (actual: {:.2}%)",
                    constraint,
                    matching,
                    if target_str.is_empty() {
                        String::new()
                    } else {
                        format!("({})", target_str)
                    },
                    (matching as f64 / self.len() as f64) * 100.0
                );

                // Check if constraint is satisfied
                let satisfied = match (constraint.lower_bound(), constraint.upper_bound()) {
                    (Some(lower), Some(upper)) => matching >= lower && matching <= upper,
                    (Some(lower), None) => matching >= lower,
                    (None, Some(upper)) => matching <= upper,
                    (None, None) => true,
                };
                s += &format!(" [{}]\n", if satisfied { "✓" } else { "✗" });
            }
        }

        write!(f, "{}", s)
    }
}

pub struct Solver {
    total: (usize, usize),
    fractional_constraints: Vec<FractionalConstraint>,
    absolute_constraints: Vec<AbsoluteConstraint>,
    verbose: bool,
    null_cost: f64,
}

impl Solver {
    pub fn new(
        total: (usize, usize),
        fractional_constraints: Vec<FractionalConstraint>,
        absolute_constraints: Vec<AbsoluteConstraint>,
    ) -> Self {
        Self {
            total,
            fractional_constraints,
            absolute_constraints,
            verbose: false,
            null_cost: DEFAULT_NULL_COST,
        }
    }

    pub fn verbose(&mut self, verbose: bool) -> &mut Self {
        self.verbose = verbose;
        self
    }

    pub fn null_cost(&mut self, null_cost: f64) -> &mut Self {
        self.null_cost = null_cost;
        self
    }

    /// Gets the set of column names that are affected by the constraints.
    fn constrained_columns(&self) -> HashSet<&String> {
        self.fractional_constraints
            .iter()
            .map(|c| c.columns().keys())
            .chain(self.absolute_constraints.iter().map(|c| c.columns().keys()))
            .flatten()
            .collect()
    }

    fn create_variables(
        &self,
        container: &mut ProblemVariables,
        table: &Table,
    ) -> HashMap<Bucket, Variable> {
        let constrained_columns = self.constrained_columns().into_iter().collect::<Vec<_>>();
        table.create_variables(container, &constrained_columns)
    }

    pub fn bucket_sizes<'a>(
        &self,
        table: &Table,
        buckets: &[&'a Bucket],
    ) -> HashMap<&'a Bucket, usize> {
        let mut bucket_sizes = HashMap::new();
        for bucket in buckets {
            let bucket_size = table.bucket_size(bucket);
            bucket_sizes.insert(*bucket, bucket_size);
        }
        bucket_sizes
    }

    fn assign_rows<'a, 'b>(
        &self,
        table: &'a Table,
        variables: &'b HashMap<Bucket, Variable>,
    ) -> HashMap<&'a Row, &'b Variable> {
        let constrained_columns = self.constrained_columns().into_iter().collect::<Vec<_>>();
        table
            .iter()
            .map(|row| {
                let bucket = row.to_bucket(&constrained_columns);
                let variable = variables.get(&bucket).unwrap_or_else(|| {
                    panic!(
                        "No variable found for bucket {:?} of variables {:?}",
                        bucket, variables
                    )
                });
                (row, variable)
            })
            .collect::<HashMap<_, _>>()
    }

    fn invert_assignments<'a, 'b>(
        &self,
        assignments: &HashMap<&'a Row, &'b Variable>,
    ) -> HashMap<&'b Variable, Vec<&'a Row>> {
        let mut inverse_assignments = HashMap::new();
        for (row, variable) in assignments {
            inverse_assignments
                .entry(*variable)
                .or_insert_with(Vec::new)
                .push(*row);
        }
        inverse_assignments
    }

    fn total_constraint(
        &self,
        variables: &HashMap<Bucket, Variable>,
        bucket_sizes: &HashMap<&Bucket, usize>,
    ) -> Vec<GLPConstraint> {
        let expr = variables
            .iter()
            .map(|(k, v)| {
                let size = bucket_sizes.get(k).unwrap();
                *v * (*size as f64)
            })
            .sum::<Expression>();

        vec![
            expr.clone().geq(self.total.0 as f64),
            expr.leq(self.total.1 as f64),
        ]
    }

    fn lower_bounds(
        &self,
        variables: &HashMap<Bucket, Variable>,
        bucket_sizes: &HashMap<&Bucket, usize>,
        constraints: &[AbsoluteConstraint],
    ) -> Vec<GLPConstraint> {
        constraints
            .iter()
            .filter_map(|constraint| {
                let expr = variables
                    .iter()
                    .map(|(k, v)| {
                        if constraint.satisfied_by_bucket(k) {
                            let size = bucket_sizes.get(k).unwrap();
                            *v * (*size as f64)
                        } else {
                            *v * 0.0
                        }
                    })
                    .sum::<Expression>();
                constraint.lower_bound().map(|lower| expr.geq(lower as f64))
            })
            .collect::<Vec<_>>()
    }

    fn upper_bounds(
        &self,
        variables: &HashMap<Bucket, Variable>,
        bucket_sizes: &HashMap<&Bucket, usize>,
        constraints: &[AbsoluteConstraint],
    ) -> Vec<GLPConstraint> {
        constraints
            .iter()
            .filter_map(|constraint| {
                let expr = variables
                    .iter()
                    .map(|(k, v)| {
                        if constraint.satisfied_by_bucket(k) {
                            let size = bucket_sizes.get(k).unwrap();
                            *v * (*size as f64)
                        } else {
                            *v * 0.0
                        }
                    })
                    .sum::<Expression>();
                constraint.upper_bound().map(|upper| expr.leq(upper as f64))
            })
            .collect::<Vec<_>>()
    }

    fn fractional_lower_bounds(
        &self,
        variables: &HashMap<Bucket, Variable>,
        bucket_sizes: &HashMap<&Bucket, usize>,
        constraints: &[FractionalConstraint],
    ) -> Vec<GLPConstraint> {
        constraints
            .iter()
            .filter_map(|constraint| {
                constraint.lower_bound().map(|lower| {
                    let expr = variables
                        .iter()
                        .map(|(bucket, var)| {
                            let size = *bucket_sizes.get(bucket).unwrap() as f64;
                            let indicator = if constraint.satisfied_by_bucket(bucket) {
                                1.0
                            } else {
                                0.0
                            };
                            *var * size * (indicator - lower)
                        })
                        .sum::<Expression>();
                    expr.geq(0.0)
                })
            })
            .collect::<Vec<_>>()
    }

    fn fractional_upper_bounds(
        &self,
        variables: &HashMap<Bucket, Variable>,
        bucket_sizes: &HashMap<&Bucket, usize>,
        constraints: &[FractionalConstraint],
    ) -> Vec<GLPConstraint> {
        constraints
            .iter()
            .filter_map(|constraint| {
                constraint.upper_bound().map(|upper| {
                    let expr = variables
                        .iter()
                        .map(|(bucket, var)| {
                            let size = *bucket_sizes.get(bucket).unwrap() as f64;
                            let indicator = if constraint.satisfied_by_bucket(bucket) {
                                1.0
                            } else {
                                0.0
                            };
                            *var * size * (indicator - upper)
                        })
                        .sum::<Expression>();
                    expr.leq(0.0)
                })
            })
            .collect::<Vec<_>>()
    }

    /// Creates the objective function for minimization. This objective penalizes
    /// buckets with more null values. The penalty is proportional to the number
    /// of null values.
    fn objective(&self, variables: &HashMap<Bucket, Variable>) -> Expression {
        variables
            .iter()
            .map(|(k, v)| {
                let num_nulls = k.iter().filter(|(_, value)| value.is_none()).count();
                *v * (self.null_cost * num_nulls as f64)
            })
            .sum::<Expression>()
    }

    fn get_sample_sizes<'a>(
        &self,
        solution: &dyn Solution,
        variables: &'a HashMap<Bucket, Variable>,
        bucket_sizes: &HashMap<&'a Bucket, usize>,
    ) -> HashMap<&'a Bucket, usize> {
        variables
            .iter()
            .map(|(k, v)| {
                let size = bucket_sizes.get(k).unwrap();
                let weight = solution.value(*v);
                (k, ((*size as f64) * weight).round() as usize)
            })
            .collect::<HashMap<_, _>>()
    }

    fn select_rows_from_solution<'a>(
        &self,
        variables: &HashMap<Bucket, Variable>,
        sample_sizes: &HashMap<&Bucket, usize>,
        inverse_assignments: &HashMap<&Variable, Vec<&'a Row>>,
    ) -> Vec<&'a Row> {
        let mut selected_row_indices = Vec::new();
        for (key, var) in variables {
            let rows = inverse_assignments.get(var).unwrap();
            let sample_size = sample_sizes.get(key).unwrap();
            for row in rows.iter().take(*sample_size) {
                selected_row_indices.push(*row);
            }
        }
        selected_row_indices
    }

    pub fn solve<'a>(&self, table: &'a Table) -> Result<Selection<'a>, SolveError> {
        // Check the total constraint
        if table.is_empty() {
            return Err(SolveError::EmptyTable);
        } else if self.total.1 > table.len() {
            return Err(SolveError::InvalidTotal {
                total: self.total.1,
                num_rows: table.len(),
            });
        }

        // Create variables and assign bidirectionally with rows
        let mut container = variables!();
        let variables = self.create_variables(&mut container, table);
        let assignments = self.assign_rows(table, &variables);
        let inverse_assignments = self.invert_assignments(&assignments);

        // Determine the size of each bucket
        let buckets = variables.keys().collect::<Vec<_>>();
        let bucket_sizes = self.bucket_sizes(table, &buckets);
        if self.verbose {
            println!("Bucket sizes:");
            for (bucket, size) in &bucket_sizes {
                println!("  {:?}: {}", bucket, size);
            }
            println!();
        }

        // Create expressions for the total constraint
        let total_constraints = self.total_constraint(&variables, &bucket_sizes);

        // Create expressions for each constraint
        let mut lower_bounds =
            self.lower_bounds(&variables, &bucket_sizes, &self.absolute_constraints);
        lower_bounds.extend(self.fractional_lower_bounds(
            &variables,
            &bucket_sizes,
            &self.fractional_constraints,
        ));

        let mut upper_bounds =
            self.upper_bounds(&variables, &bucket_sizes, &self.absolute_constraints);
        upper_bounds.extend(self.fractional_upper_bounds(
            &variables,
            &bucket_sizes,
            &self.fractional_constraints,
        ));
        if self.verbose {
            println!("Total constraints:");
            for constraint in &total_constraints {
                println!("  {:?}", constraint);
            }
            println!();
            println!("Lower bounds:");
            for constraint in &lower_bounds {
                println!("  {:?}", constraint);
            }
            println!();
            println!("Upper bounds:");
            for constraint in &upper_bounds {
                println!("  {:?}", constraint);
            }
            println!();
        }

        // Create the optimization target
        let objective = self.objective(&variables);

        // Define the problem
        let problem = container
            .minimise(objective)
            .using(default_solver)
            .with_all(total_constraints)
            .with_all(lower_bounds)
            .with_all(upper_bounds);

        // Run the solver
        let solution = problem.solve().map_err(|_| {
            // Collect bucket sizes for error reporting
            let bucket_sizes_map = variables
                .keys()
                .map(|bucket| {
                    let size = bucket_sizes.get(bucket).unwrap();
                    (bucket.clone(), *size)
                })
                .collect();

            SolveError::Infeasible {
                bucket_sizes: bucket_sizes_map,
                fractional_constraints: self.fractional_constraints.clone(),
                absolute_constraints: self.absolute_constraints.clone(),
            }
        })?;

        // Extract the values from the solution
        let sample_sizes = self.get_sample_sizes(&solution, &variables, &bucket_sizes);

        // Select the rows using the sample sizes for each bucket
        let selected_rows =
            self.select_rows_from_solution(&variables, &sample_sizes, &inverse_assignments);

        // Finalize the selection
        let selection = Selection {
            variables: variables.clone(),
            rows: selected_rows,
            sample_sizes: sample_sizes
                .into_iter()
                .map(|(k, v)| (k.clone(), v))
                .collect(),
            fractional_constraints: self.fractional_constraints.clone(),
            absolute_constraints: self.absolute_constraints.clone(),
        };
        Ok(selection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use std::str::FromStr;

    fn create_test_table() -> Table {
        let mut rows = vec![
            Row::new(
                "1".to_string(),
                vec![
                    ("category".to_string(), Some("A".to_string())),
                    ("value".to_string(), Some("1".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Row::new(
                "2".to_string(),
                vec![
                    ("category".to_string(), Some("A".to_string())),
                    ("value".to_string(), Some("2".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Row::new(
                "3".to_string(),
                vec![
                    ("category".to_string(), Some("B".to_string())),
                    ("value".to_string(), Some("3".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ];
        Table::new(&mut rows)
    }

    #[test]
    fn test_basic_solve() {
        let table = create_test_table();
        let solver = Solver::new((2, 2), vec![], vec![]);
        let result = solver.solve(&table).unwrap();

        assert_eq!(result.len(), 2);
    }

    #[test]
    fn test_invalid_total() {
        let table = create_test_table();
        let solver = Solver::new((4, 4), vec![], vec![]);
        match solver.solve(&table) {
            Err(SolveError::InvalidTotal { total, num_rows }) => {
                assert_eq!(total, 4);
                assert_eq!(num_rows, 3);
            }
            _ => panic!("Expected InvalidTotal error"),
        }
    }

    #[rstest]
    #[case(1, "category", "A", 1)]
    #[case(2, "category", "A", 2)]
    fn test_absolute_constraint(
        #[case] total: usize,
        #[case] column: &str,
        #[case] value: &str,
        #[case] target: usize,
    ) {
        let table = create_test_table();
        let constraint =
            AbsoluteConstraint::from_str(&format!("{}:{} = {}", column, value, target)).unwrap();
        let solver = Solver::new((total, total), vec![], vec![constraint]);
        let result = solver.solve(&table).unwrap();

        let matching_rows = result
            .rows()
            .iter()
            .filter(|row| row.get(column).unwrap() == value)
            .count();
        assert_eq!(matching_rows, target);
    }

    #[test]
    fn test_fractional_constraint() {
        let table = create_test_table();
        let constraint = FractionalConstraint::from_str("category:A = 0.5").unwrap();
        let solver = Solver::new((2, 2), vec![constraint], vec![]);
        let result = solver.solve(&table).unwrap();

        let a_count = result
            .rows()
            .iter()
            .filter(|row| row.get("category").unwrap() == "A")
            .count();
        assert_eq!(a_count, 1); // 50% of 2 is 1
    }

    #[test]
    fn test_fractional_constraint_with_total_range() {
        let mut rows = vec![
            Row::new(
                "1".to_string(),
                vec![("category".to_string(), Some("A".to_string()))]
                    .into_iter()
                    .collect(),
            ),
            Row::new(
                "2".to_string(),
                vec![("category".to_string(), Some("B".to_string()))]
                    .into_iter()
                    .collect(),
            ),
        ];
        let table = Table::new(&mut rows);
        let constraint = FractionalConstraint::from_str("category:A >= 0.75").unwrap();
        let solver = Solver::new((1, 2), vec![constraint], vec![]);
        let result = solver.solve(&table).unwrap();

        assert_eq!(result.len(), 1);
        assert!(result
            .rows()
            .iter()
            .all(|row| row.get("category") == Some("A")));
    }

    #[test]
    fn test_empty_table() {
        let mut rows = Vec::new();
        let table = Table::new(&mut rows);
        let solver = Solver::new((0, 0), vec![], vec![]);
        match solver.solve(&table) {
            Err(SolveError::EmptyTable) => (),
            _ => panic!("Expected EmptyTable error"),
        }
    }

    #[test]
    fn test_constrained_columns() {
        let fractional = FractionalConstraint::from_str("col1:val1 >= 0.5").unwrap();
        let absolute = AbsoluteConstraint::from_str("col2:val2 >= 1").unwrap();
        let solver = Solver::new((1, 1), vec![fractional], vec![absolute]);

        let columns = solver.constrained_columns();
        assert!(columns.contains(&"col1".to_string()));
        assert!(columns.contains(&"col2".to_string()));
        assert_eq!(columns.len(), 2);
    }

    #[test]
    fn test_infeasible_problem() {
        let table = create_test_table();

        // Create impossible constraints:
        // - 100% must be category A (2 rows)
        // - Total of 3 rows required
        let fractional = FractionalConstraint::from_str("category:A = 1.0").unwrap();
        let solver = Solver::new((3, 3), vec![fractional], vec![]);

        match solver.solve(&table) {
            Err(SolveError::Infeasible {
                bucket_sizes,
                fractional_constraints,
                absolute_constraints,
            }) => {
                // Verify bucket sizes are reported
                assert!(bucket_sizes.len() > 0);

                // Verify constraints are reported
                assert_eq!(fractional_constraints.len(), 1);
                assert_eq!(absolute_constraints.len(), 0);

                // Verify the fractional constraint matches what we set
                let constraint = &fractional_constraints[0];
                assert_eq!(constraint.lower_bound(), Some(1.0));
                assert_eq!(constraint.upper_bound(), Some(1.0));
            }
            _ => panic!("Expected Infeasible error"),
        }
    }

    #[test]
    fn test_to_string_with_constraints() {
        let table = create_test_table();
        let fractional = FractionalConstraint::from_str("category:A = 0.5").unwrap();
        let absolute = AbsoluteConstraint::from_str("category:B = 1").unwrap();
        let solver = Solver::new((2, 2), vec![fractional], vec![absolute]);
        let result = solver.solve(&table).unwrap();

        let output = result.to_string();
        println!("{}", output);

        // Check that the output contains bucket sizes
        assert!(output.contains("Total: 2 rows"));

        // Check that it contains constraint sections
        assert!(output.contains("Fractional Constraints:"));
        assert!(output.contains("category:A >= 0.5 <= 0.5"));
        assert!(output.contains("Absolute Constraints:"));
        assert!(output.contains("category:B >= 1 <= 1"));

        // Check that it shows satisfaction status
        assert!(output.contains("[✓]") || output.contains("[✗]"));
    }

    #[test]
    fn test_count_matching_rows() {
        let table = create_test_table();
        // Select 2 rows total, with exactly 1 category B
        let absolute = AbsoluteConstraint::from_str("category:B = 1").unwrap();
        let solver = Solver::new((2, 2), vec![], vec![absolute]);
        let result = solver.solve(&table).unwrap();

        // Verify that count_matching_rows returns 1 for category B
        let count_b =
            result.count_matching_rows(&AbsoluteConstraint::from_str("category:B = 1").unwrap());
        assert_eq!(
            count_b, 1,
            "Should only count category B rows from selected rows"
        );

        // Verify total selected rows
        assert_eq!(result.len(), 2, "Should have selected exactly 2 rows");
    }

    #[test]
    fn test_large_table_with_absolute_constraint() {
        // Create a test table with 1000 rows
        let mut rows = Vec::new();
        for i in 0..1000 {
            let is_biopsy = i < 100; // First 100 rows are biopsy proven
            let is_malignant = i < 50; // First 50 rows are malignant
            rows.push(Row::new(
                i.to_string(),
                vec![
                    ("is_biopsy_proven".to_string(), Some(is_biopsy.to_string())),
                    ("is_malignant".to_string(), Some(is_malignant.to_string())),
                ]
                .into_iter()
                .collect(),
            ));
        }
        let table = Table::new(&mut rows);

        // Create constraint: at least 25 biopsy proven non-malignant cases
        let constraint =
            AbsoluteConstraint::from_str("is_biopsy_proven:true is_malignant:false >= 25").unwrap();

        // Select 800 total cases
        let solver = Solver::new((800, 800), vec![], vec![constraint.clone()]);
        let result = solver.solve(&table).unwrap();

        // Count matching rows in the selection
        let matching = result.count_matching_rows(&constraint);
        assert!(
            matching >= 25,
            "Expected at least 25 matching rows, got {}",
            matching
        );
        assert!(
            matching < 800,
            "Expected fewer than 800 matching rows, got {}",
            matching
        );

        // Verify total selected rows
        assert_eq!(result.len(), 800, "Expected 800 total rows");
    }
}
