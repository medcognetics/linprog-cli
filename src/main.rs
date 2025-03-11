use std::error::Error;
use std::path::PathBuf;
use std::str::FromStr;

use clap::{Parser, ValueHint};
use good_lp::{constraint, default_solver, variables, Solution, SolverModel};
use std::collections::HashSet;
use case_selector::constraint::{FractionalConstraint, AbsoluteConstraint, Constraint};
use case_selector::table::Table;
use case_selector::solve::Solver;

#[derive(Parser, Debug)]
#[command(author = "Scott Chase Waggener", version = env!("CARGO_PKG_VERSION"), about = "Select test cases from a Parquet file", long_about = None)]
struct Args {
    #[arg(help = "Path to Parquet file containing case information")]
    source: PathBuf,

    #[arg(
        help = "Index column",
        long = "index",
        short = 'i',
        default_value_t = String::from("study_instance_uid")
    )]
    index_column: String,

    #[arg(help = "Total number of cases to select", long = "total", short = 't')]
    total: usize,

    #[arg(
        short = 'f',
        long = "fractional",
        help = "Fractional constraints. Each constraint should be quoted: 'column:value [>= lower] [<= upper]'. Multiple constraints can be specified by repeating the flag.",
        value_name = "CONSTRAINT",
        num_args = 1..,
        value_parser = parse_quoted_constraint::<FractionalConstraint>
    )]
    fractional_constraints: Vec<FractionalConstraint>,

    #[arg(
        short = 'a',
        long = "absolute",
        help = "Absolute (integer) constraints. Each constraint should be quoted: 'column:value [>= lower] [<= upper]'. Multiple constraints can be specified by repeating the flag.",
        value_name = "CONSTRAINT",
        num_args = 1..,
        value_parser = parse_quoted_constraint::<AbsoluteConstraint>
    )]
    absolute_constraints: Vec<AbsoluteConstraint>,
}

fn parse_quoted_constraint<T: FromStr<Err = String>>(s: &str) -> Result<T, String> {
    T::from_str(s)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();

    // Constraints are already parsed by clap
    println!("Parsed {} fractional constraints", args.fractional_constraints.len());
    println!("Parsed {} absolute constraints", args.absolute_constraints.len());

    // Read the parquet file
    let mut columns = HashSet::new();
    for constraint in args.fractional_constraints.iter() {
        columns.extend(constraint.columns().keys());
    }
    for constraint in args.absolute_constraints.iter() {
        columns.extend(constraint.columns().keys());
    }
    let table = Table::try_from_parquet(
        args.source, 
        columns.iter().map(|s| s.as_str()).collect::<Vec<_>>().as_slice(),
        &args.index_column
    )?;
    println!("Read {} rows", table.len());

    let solver = Solver::new(args.total, args.fractional_constraints, args.absolute_constraints);
    let selected = solver.solve(&table)?;
    println!("{}", selected.to_string());

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_quoted_constraint() {
        // Test fractional constraints
        let valid_frac = parse_quoted_constraint::<FractionalConstraint>("col1:val1 >= 0.5 <= 1.0");
        assert!(valid_frac.is_ok());

        let invalid_frac = parse_quoted_constraint::<FractionalConstraint>("invalid");
        assert!(invalid_frac.is_err());

        // Test absolute constraints
        let valid_abs = parse_quoted_constraint::<AbsoluteConstraint>("col1:val1 >= 5 <= 10");
        assert!(valid_abs.is_ok());

        let invalid_abs = parse_quoted_constraint::<AbsoluteConstraint>("col1:val1 >= -1");
        assert!(invalid_abs.is_err());
    }

    #[test]
    fn test_parse_constraints_with_spaces() {
        // These would be quoted on the command line
        let frac = parse_quoted_constraint::<FractionalConstraint>("modality:CT >= 0.3 <= 0.5");
        assert!(frac.is_ok());
        
        let abs = parse_quoted_constraint::<AbsoluteConstraint>("body_part:CHEST = 10");
        assert!(abs.is_ok());
    }
}
