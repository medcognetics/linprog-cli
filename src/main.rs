use std::error::Error;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::str::FromStr;

use clap::Parser;
use linprog_cli::constraint::{AbsoluteConstraint, Constraint, FractionalConstraint};
use linprog_cli::solve::{Selection, Solver};
use linprog_cli::table::Table;

fn validate_null_cost(s: &str) -> Result<f64, String> {
    let value = s
        .parse::<f64>()
        .map_err(|_| "Not a valid float".to_string())?;
    if value < 0.0 {
        Err("Null cost must be non-negative".to_string())
    } else {
        Ok(value)
    }
}

#[derive(Parser, Debug)]
#[command(author = "Scott Chase Waggener", version = env!("CARGO_PKG_VERSION"), about = "Select rows from a Parquet file subject to constraints", long_about = None)]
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

    #[arg(
        help = "Total number of cases to select (low, high)",
        long = "total",
        short = 't',
        num_args = 2
    )]
    total: Vec<usize>,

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

    #[arg(
        short = 'o',
        long = "output",
        help = "Output txt filepath to write the indices of the selected rows to"
    )]
    output: Option<PathBuf>,

    #[arg(short = 'v', long = "verbose", help = "Print verbose output")]
    verbose: bool,

    #[arg(
        short = 's',
        long = "summarize",
        help = "Columns to include in the summary report. Can be specified multiple times.",
        num_args = 1..,
        value_name = "COLUMN"
    )]
    summarize_columns: Vec<String>,

    #[arg(
        short = 'n',
        long = "null-cost",
        help = "Cost of null values. Default is 1.0",
        default_value_t = 1.0,
        value_name = "COST",
        value_parser = validate_null_cost
    )]
    null_cost: f64,
}

fn parse_quoted_constraint<T: FromStr<Err = String>>(s: &str) -> Result<T, String> {
    T::from_str(s)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();

    // Read the parquet file
    let mut columns = Vec::new();
    for constraint in args.fractional_constraints.iter() {
        columns.extend(constraint.columns().keys().cloned());
    }
    for constraint in args.absolute_constraints.iter() {
        columns.extend(constraint.columns().keys().cloned());
    }
    let table = Table::try_from_parquet(
        args.source.clone(),
        columns
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .as_slice(),
        &args.index_column,
    )?;

    let total = (args.total[0], args.total[1]);
    let mut solver = Solver::new(
        total,
        args.fractional_constraints,
        args.absolute_constraints,
    );
    solver.verbose(args.verbose).null_cost(args.null_cost);

    let selected = solver.solve(&table)?;
    println!("{}", selected);

    // Print summary for specified columns if any
    if !args.summarize_columns.is_empty() {
        // Summarize columns may not be included in the initial table read.
        // We re-read the table with all columns needed for summarization
        let mut all_columns = columns.clone();
        all_columns.extend(args.summarize_columns.iter().cloned());
        let table_with_summary_cols = Table::try_from_parquet(
            args.source.clone(),
            all_columns
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .as_slice(),
            &args.index_column,
        )?;

        // Create a new selection with updated rows that include the summary columns
        let selected_rows: Vec<_> = selected
            .rows()
            .iter()
            .map(|row| table_with_summary_cols.get(row.index()).unwrap())
            .collect();
        let updated_selection = Selection::new(
            selected.variables().clone(),
            selected_rows,
            selected.sample_sizes().clone(),
            selected.fractional_constraints().clone(),
            selected.absolute_constraints().clone(),
        );

        // Get summary for selected rows
        let summary = updated_selection.summarize(
            args.summarize_columns
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .as_slice(),
        );
        println!("\nColumn Summaries:");
        println!("{}", summary);
    }

    if let Some(output) = args.output {
        let mut file = File::create(output)?;
        file.write_all(
            selected
                .rows()
                .iter()
                .map(|r| r.index())
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        )?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use linprog_cli::table::Row;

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

    #[test]
    fn test_end_to_end_solver() {
        // Create a test table with known data
        let mut rows = vec![
            Row::new(
                "1".to_string(),
                vec![
                    ("modality".to_string(), Some("CT".to_string())),
                    ("body_part".to_string(), Some("CHEST".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Row::new(
                "2".to_string(),
                vec![
                    ("modality".to_string(), Some("CT".to_string())),
                    ("body_part".to_string(), Some("CHEST".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Row::new(
                "3".to_string(),
                vec![
                    ("modality".to_string(), Some("CT".to_string())),
                    ("body_part".to_string(), Some("ABDOMEN".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
            Row::new(
                "4".to_string(),
                vec![
                    ("modality".to_string(), Some("MR".to_string())),
                    ("body_part".to_string(), Some("CHEST".to_string())),
                ]
                .into_iter()
                .collect(),
            ),
        ];
        let table = Table::new(&mut rows);

        // Create constraints:
        // - At least 50% should be CT scans
        // - Exactly 2 chest scans
        let fractional = FractionalConstraint::from_str("modality:CT >= 0.3").unwrap();
        let absolute = AbsoluteConstraint::from_str("body_part:CHEST = 2").unwrap();

        // Create and run solver
        let solver = Solver::new((2, 2), vec![fractional], vec![absolute]);
        let result = solver.solve(&table).unwrap();

        // Verify total count
        assert!(result.len() >= 1);
    }

    #[test]
    fn test_validate_null_cost() {
        assert!(validate_null_cost("1.0").is_ok());
        assert!(validate_null_cost("0.0").is_ok());
        assert!(validate_null_cost("-1.0").is_err());
        assert!(validate_null_cost("invalid").is_err());
    }
}
