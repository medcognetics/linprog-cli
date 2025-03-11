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

#[derive(Debug, Snafu)]
pub enum SolveError {
    #[snafu(display("Total {} is less than the number of input rows {}", total, num_rows))]
    InvalidTotal { total: usize, num_rows: usize },
    #[snafu(display("Infeasible problem"))]
    Infeasible,
}

pub struct Selection<'a> {
    variables: HashMap<Bucket, Variable>,
    rows: Vec<&'a Row>, // Store indices instead of references
    sample_sizes: HashMap<Bucket, usize>,
}

impl<'a> Selection<'a> {
    pub fn new(
        variables: HashMap<Bucket, Variable>,
        rows: Vec<&'a Row>,
        sample_sizes: HashMap<Bucket, usize>,
    ) -> Self {
        Self {
            variables,
            rows,
            sample_sizes,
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
}

impl<'a> ToString for Selection<'a> {
    fn to_string(&self) -> String {
        let mut s = String::new();
        s += "Solution:\n";
        for (key, size) in &self.sample_sizes {
            let percent = (*size as f64 / self.len() as f64) * 100.0;
            s += &format!("  {:?}: {} ({:.2}%)\n", key, size, percent);
        }
        s += &format!("Total: {} rows", self.len());
        s
    }
}

pub struct Solver {
    total: usize,
    fractional_constraints: Vec<FractionalConstraint>,
    absolute_constraints: Vec<AbsoluteConstraint>,
}

impl Solver {
    pub fn new(
        total: usize,
        fractional_constraints: Vec<FractionalConstraint>,
        absolute_constraints: Vec<AbsoluteConstraint>,
    ) -> Self {
        Self {
            total,
            fractional_constraints,
            absolute_constraints,
        }
    }

    /// Gets the set of column names that are affected by the constraints.
    pub fn constrained_columns(&self) -> HashSet<&String> {
        self.fractional_constraints
            .iter()
            .map(|c| c.columns().keys())
            .chain(self.absolute_constraints.iter().map(|c| c.columns().keys()))
            .flat_map(|c| c)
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

    fn bucket_sizes<'a>(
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
                let variable = variables.get(&bucket).unwrap();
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
    ) -> GLPConstraint {
        variables
            .iter()
            .map(|(k, v)| {
                let size = bucket_sizes.get(k).unwrap();
                *v * (*size as f64)
            })
            .sum::<Expression>()
            .eq(self.total as f64)
    }

    fn lower_bounds(
        &self,
        variables: &HashMap<Bucket, Variable>,
        bucket_sizes: &HashMap<&Bucket, usize>,
        constraints: &Vec<AbsoluteConstraint>,
    ) -> Vec<GLPConstraint> {
        constraints
            .iter()
            .map(|constraint| {
                let expr = variables
                    .iter()
                    .map(|(k, v)| {
                        if constraint.applies_to_bucket(k) {
                            let size = bucket_sizes.get(k).unwrap();
                            *v * (*size as f64)
                        } else {
                            *v * 0.0
                        }
                    })
                    .sum::<Expression>();
                match constraint.lower_bound() {
                    Some(lower) => Some(expr.geq(lower as f64)),
                    None => None,
                }
            })
            .filter_map(|c| c)
            .collect::<Vec<_>>()
    }

    fn upper_bounds(
        &self,
        variables: &HashMap<Bucket, Variable>,
        bucket_sizes: &HashMap<&Bucket, usize>,
        constraints: &Vec<AbsoluteConstraint>,
    ) -> Vec<GLPConstraint> {
        constraints
            .iter()
            .map(|constraint| {
                let expr = variables
                    .iter()
                    .map(|(k, v)| {
                        if constraint.applies_to_bucket(k) {
                            let size = bucket_sizes.get(k).unwrap();
                            *v * (*size as f64)
                        } else {
                            *v * 0.0
                        }
                    })
                    .sum::<Expression>();
                match constraint.upper_bound() {
                    Some(upper) => Some(expr.leq(upper as f64)),
                    None => None,
                }
            })
            .filter_map(|c| c)
            .collect::<Vec<_>>()
    }

    fn objective(&self, variables: &HashMap<Bucket, Variable>) -> Expression {
        variables
            .iter()
            .map(|(k, v)| {
                if k.iter().any(|(_, value)| value.is_none()) {
                    *v * 1.0
                } else {
                    *v * 0.0
                }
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
            for i in 0..*sample_size {
                selected_row_indices.push(rows[i]);
            }
        }
        selected_row_indices
    }

    pub fn solve<'a>(&self, table: &'a Table) -> Result<Selection<'a>, SolveError> {
        // Check the total constraint
        if self.total > table.len() {
            return Err(SolveError::InvalidTotal {
                total: self.total,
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

        // Convert fractional constraints to absolute constraints
        let converted_constraints = self
            .fractional_constraints
            .iter()
            .map(|c| c.to_absolute(self.total))
            .collect::<Vec<_>>();
        let all_constraints = converted_constraints
            .into_iter()
            .chain(self.absolute_constraints.iter().map(|c| c.clone()))
            .collect::<Vec<_>>();

        // Create expression for the total constraint
        let total_constraint = self.total_constraint(&variables, &bucket_sizes);

        // Create expressions for each constraint
        // The program is a system of linear equations, with integer coefficients (bucket sizes)
        // and floating point variables on [0, 1] giving the fraction of that bucket to draw from.
        // The right hand size of the expression is the integer constraint target.
        let lower_bounds = self.lower_bounds(&variables, &bucket_sizes, &all_constraints);
        let upper_bounds = self.upper_bounds(&variables, &bucket_sizes, &all_constraints);

        // Create the optimization target - minimize the use of variables with null values.
        // Null variables will have a positive cost, and non-null variables will have a cost of 0.
        let objective = self.objective(&variables);

        // Define the problem
        let problem = container
            .minimise(objective)
            .using(default_solver)
            .with(total_constraint)
            .with_all(lower_bounds)
            .with_all(upper_bounds);

        // Run the solver
        let solution = problem.solve().unwrap();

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
        };
        Ok(selection)
    }
}
