# Linear Programming Tool

This tool provides a CLI interface for solving constrained optimization problems using linear programming. Tabular data is provided as input in the form of a Parquet file. Each row represents an element that can be selected as part of the optimization solution. Columns provide attributes over which constraints can be applied.

## Building

To build the `linprog-cli` binary, run

```bash
cargo build --release
```

The binary will be located in `target/release/linprog-cli`.

## Usage

The CLI expects a Parquet file as input containing an index column and any number of columns subject to constraints. Additionally, a lower and upper bound on the number of rows to select must be provided.

Constraints can be provided as absolute integers or fractional probabilities. Furthermore,
constraints can be conditioned on multiple columns. Below are some examples of constraint flags
and their meanings:

- `-t 400 600` - Select between 400 and 600 rows
- `-t 800 800` - Select exactly 800 rows
- `-f 'col1:true >= 0.48'` - At least 48% of the selection should have column `col1=true`
- `-a 'col1:false col2:1 <= 50'` - At most 50 rows should have column `col1=false` and column `col2=1`
- `-a 'col2:true = 50'` - Select exactly 50 rows with column `col2=true`

In the event that some columns contain null values, the tool can prioritize selecting
with fewer null values by providing the `-n` flag. This flag sets the cost associated with selecting a null value. The cost should be a non-negative float.

When multiple rows can equally satisfy the constraints, the tool will select the case with the lowest index.

### Example

To select between 800 and 840 rows that are comprised of at least 48% rows with `col1=true`
and 48% rows with `col1=false`, run

```bash
./target/release/linprog-cli \
    table.parquet \
    -t 800 840 \
    -f 'col1:true >= 0.48' \
    -f 'col1:false >= 0.48' \
    -o 'selected_rows.txt'
```

The indices of the selected rows will be written to `selected_rows.txt`. The tool can be run without the `-o` flag, which prints solution information to the console but does not write any files. There is a `-v` flag that prints verbose information about the system of equations being solved.


### Best Practices

The following are suggestions for how to use the tool effectively:
- Use equality constraints sparingly. Instead, prefer inequality constraints with potentially
  small ranges to provide some flexibility.
- Start with a small number of constraints and gradually add more.
- Use the `-v` flag to troubleshoot issues such as infeasibility.


## Limitations

- The CLI does not have strong support for parsing column names or values with spaces.
- Continuous-valued columns will not be handled correctly. Consider applying a discretization
  when creating the input Parquet file