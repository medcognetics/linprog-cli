use good_lp::{constraint, default_solver, variables, Solution, SolverModel, Constraint as GLPConstraint, ResolutionError, Variable, Expression};
use std::collections::HashMap;
use crate::table::{Table, Row};
use crate::constraint::{Constraint, FractionalConstraint, AbsoluteConstraint};
use snafu::{Snafu, ResultExt};
use std::collections::HashSet;

#[derive(Debug, Snafu)]
pub enum SolveError {
    #[snafu(display("Total {} is less than the number of input rows {}", total, num_rows))]
    InvalidTotal {
        total: usize,
        num_rows: usize,
    },
    #[snafu(display("Infeasible problem"))]
    Infeasible,
}

pub struct Selection {
    variables: HashMap<Vec<(String, Option<String>)>, Variable>,
    rows: Vec<String>, // Store indices instead of references
    sample_sizes: HashMap<Vec<(String, Option<String>)>, usize>,
}

impl Selection {
    pub fn new(variables: HashMap<Vec<(String, Option<String>)>, Variable>, rows: Vec<&Row>, sample_sizes: HashMap<Vec<(String, Option<String>)>, usize>) -> Self {
        Self { 
            variables,
            rows: rows.iter().map(|r| r.index().to_string()).collect(),
            sample_sizes 
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl ToString for Selection {
    fn to_string(&self) -> String {
        let mut s = String::new();
        s += "Solution:\n";
        for (key, size) in &self.sample_sizes {
            s += &format!("  {:?}: {}\n", key, size);
        }
        s += &format!("Total: {} rows\n", self.len());
        s
    }
}

pub struct Solver {
    total: usize,
    fractional_constraints: Vec<FractionalConstraint>,
    absolute_constraints: Vec<AbsoluteConstraint>,
}

impl Solver {

    pub fn new(total: usize, fractional_constraints: Vec<FractionalConstraint>, absolute_constraints: Vec<AbsoluteConstraint>) -> Self {
        Self {
            total,
            fractional_constraints,
            absolute_constraints,
        }
    }

    pub fn constrained_columns(&self) -> HashSet<&String> {
        let mut columns = HashSet::new();
        for constraint in &self.fractional_constraints {
            for (colname, _) in constraint.columns() {
                columns.insert(colname);
            }
        }
        for constraint in &self.absolute_constraints {
            for (colname, _) in constraint.columns() {
                columns.insert(colname);
            }
        }
        columns
    }

    pub fn solve(&self, table: &Table) -> Result<Selection, SolveError> {
        // Check the total constraint
        if self.total > table.len() {
            return Err(SolveError::InvalidTotal {
                total: self.total,
                num_rows: table.len(),
            });
        }

        // Create variables
        let mut container = variables!();
        let constrained_columns = self.constrained_columns().into_iter().collect::<Vec<_>>();
        let variables = table.create_variables(&mut container, &constrained_columns);
        println!("Created {} variables", variables.len());

        // Assign each row to a variable using the index as the key
        let mut assignments = HashMap::new();
        let mut inverse_assignments = HashMap::new();
        for row in table.sorted_iter() {
            let combination = constrained_columns.iter()
                .map(|&col| {
                    let value = row.get(col).map(|s| s.to_string());
                    (col.clone(), value)
                })
                .collect::<Vec<_>>();
            assignments.insert(row.index(), variables.get(&combination).unwrap());
            inverse_assignments.entry(variables.get(&combination).unwrap()).or_insert_with(Vec::new).push(row.index());
        }

        // Calculate bucket sizes for each variable
        let mut bucket_sizes = HashMap::new();
        for (combination, var) in &variables {
            let bucket_size = assignments.iter()
                .filter(|(_, assigned_var)| **assigned_var == var)
                .count();
            bucket_sizes.insert(combination, bucket_size);
        }
        for (key, size) in &bucket_sizes {
            println!("Bucket size for {:?}: {}", key, size);
        }

        // Convert fractional constraints to absolute constraints
        let converted_constraints = self.fractional_constraints.iter().map(|c| c.to_absolute(self.total)).collect::<Vec<_>>();
        let all_constraints = converted_constraints.iter().chain(self.absolute_constraints.iter()).collect::<Vec<_>>();
        for constraint in &all_constraints {
            println!("{}", constraint.to_string());
        }

        // Create expression for the total constraint
        let total_bound = variables
            .iter()
            .map(|(k, v)| {
                let size = bucket_sizes.get(k).unwrap();
                *v * (*size as f64)
            })
            .sum::<Expression>()
            .eq(self.total as f64);

        // Create expressions for each constraint
        // The program is a system of linear equations, with integer coefficients (bucket sizes)
        // and floating point variables on [0, 1] giving the fraction of that bucket to draw from.
        // The right hand size of the expression is the integer constraint target.
        let lower_bounds = all_constraints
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
                    None => None
                }
            })
            .filter_map(|c| c)
            .collect::<Vec<_>>();
        let upper_bounds = all_constraints
            .into_iter()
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
                    None => None
                }
            })
            .filter_map(|c| c)
            .collect::<Vec<_>>();

        println!("Total bound: {:?}", total_bound);
        for bound in &lower_bounds {
            println!("Lower bound: {:?}", bound);
        }
        for bound in &upper_bounds {
            println!("Upper bound: {:?}", bound);
        }

        // Create the optimization target - minimize the use of variables with null values.
        // Null variables will have a positive cost, and non-null variables will have a cost of 0.
        let objective = variables
            .iter()
            .map(|(k, v)| {
                if k.iter().any(|(_, value)| value.is_none()) {
                    *v * 1.0
                } else {
                    *v * 0.0
                }
            })
            .sum::<Expression>();

        // Define the problem
        let problem = container
            .minimise(objective)
            .using(default_solver)
            .with(total_bound)
            .with_all(lower_bounds)
            .with_all(upper_bounds);
        println!("{:?}", problem);

        // Run the solver
        let solution = problem.solve().unwrap();
        println!("Raw Solution: {:?}", solution);

        // Extract the values from the solution
        let sample_sizes = variables
            .iter()
            .map(|(k, v)| {
                let size = bucket_sizes.get(k).unwrap();
                let weight = solution.value(*v);
                (k, ((*size as f64) * weight).round() as usize)
            })
            .collect::<HashMap<_, _>>();

        // Verify that each value in the inverse lookup is sorted by index
        let mut selected_row_indices = Vec::new();
        for (key, var) in &variables {
            let rows = inverse_assignments.get(var).unwrap();
            let sample_size = sample_sizes.get(key).unwrap();
            for i in 0..*sample_size {
                selected_row_indices.push(rows[i]);
            }
        }
        let selected_rows = selected_row_indices
            .iter()
            .map(|i| table.get(i).unwrap())
            .collect::<Vec<_>>();

        // Build the selection
        let sample_sizes = sample_sizes.into_iter().map(|(k, v)| (k.clone(), v)).collect::<HashMap<_, _>>();
        let selection = Selection {
            variables,
            rows: selected_row_indices.iter().map(|i| i.to_string()).collect(),
            sample_sizes,
        };
        Ok(selection)
    }

}