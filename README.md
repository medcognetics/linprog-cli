# Case Selector

A tool for applying linear programming to select test cases from a Parquet file subject to constraints. This tool can be seen more generally as a tool for selecting a subset of rows from a table subject to constraints.

## Building

To build the `select-cases` binary, run

```bash
cargo build --release
```

The binary will be located in `target/release/select-cases`.

## Usage

The case selector expects a Parquet file as input containing an index column and any number of columns subject to constraints. Additionally, a lower and upper bound on the number of cases to select must be provided.

Constraints can be provided as absolute integers or fractional probabilities. Furthermore,
constraints can be conditioned on multiple columns. Below are some examples of constraint flags
and their meanings:

- `-t 400 600` - Select between 400 and 600 cases
- `-t 800 800` - Select exactly 800 cases
- `-f 'is_malignant:true >= 0.48'` - At least 48% of the selection should have column `is_malignant=true`
- `-a 'is_malignant:false birads:1 <= 50'` - At most 50 cases should have column `is_malignant=false` and column `birads=1`
- `-a 'biopsy_proven:true = 50'` - Select exactly 50 cases with column `biopsy_proven=true`

In the event that some columns contain null values, the case selector can prioritize selecting
with fewer null values by providing the `-n` flag. This flag sets the cost associated with selecting a null value. The cost should be a non-negative float.

When multiple cases can equally satisfy the constraints, the case selector will select the case with the lowest index.

### Example

To select between 800 and 840 cases that are comprised of at least 48% malignant cases
and 48% benign cases, run

```bash
./target/release/select-cases \
    table.parquet \
    -t 800 840 \
    -f 'is_malignant:true >= 0.48' \
    -f 'is_malignant:false >= 0.48' \
    -o 'selected_cases.txt'
```

The indices of the selected cases will be written to `selected_cases.txt`. The tool can be run without the `-o` flag, which prints solution information to the console but does not write any files. There is a `-v` flag that prints verbose information about the system of equations being solved.


### Best Practices

The following are suggestions for how to use the case selector effectively:
- Use equality constraints sparingly. Instead, prefer inequality constraints with potentially
  small ranges to provide some flexibility.
- Start with a small number of constraints and gradually add more.
- Use the `-v` flag to troubleshoot issues such as infeasibility.


## Limitations

- The CLI does not have strong support for parsing column names or values with spaces.
- Continuous-valued columns will not be handled correctly. Consider applying a discretization
  when creating the input Parquet file