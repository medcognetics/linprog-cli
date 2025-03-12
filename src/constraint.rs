use std::collections::HashMap;
use std::fmt;
use std::fmt::Display;
use std::str::FromStr;
use std::string::ToString;

use crate::bucket::Bucket;

pub trait Constraint<T: PartialEq + PartialOrd> {
    fn columns(&self) -> &HashMap<String, String>;
    fn lower_bound(&self) -> Option<T>;
    fn upper_bound(&self) -> Option<T>;

    /// Returns a sorted iterator over the coefficient keys
    fn sorted_keys(&self) -> impl Iterator<Item = &String> {
        let mut keys: Vec<_> = self.columns().keys().collect();
        keys.sort();
        keys.into_iter()
    }

    fn is_equality(&self) -> bool {
        match (self.lower_bound(), self.upper_bound()) {
            (Some(lower), Some(upper)) => lower == upper,
            _ => false,
        }
    }

    fn applies_to_column(&self, column: &str) -> bool {
        self.columns().contains_key(column)
    }

    fn get(&self, column: &str) -> Option<&str> {
        self.columns().get(column).map(|s| s.as_str())
    }

    /// Check if any columns in a bucket are part of this constraint
    fn applies_to_bucket(&self, bucket: &Bucket) -> bool {
        bucket.iter().any(|(col, val)| {
            if let Some(val) = val {
                if let Some(expected) = self.columns().get(col) {
                    expected == val
                } else {
                    false
                }
            } else {
                self.columns().contains_key(col)
            }
        })
    }

    /// Check if all aspects of this constraint are satisfied by the bucket
    fn satisfied_by_bucket(&self, bucket: &Bucket) -> bool {
        self.columns()
            .iter()
            .all(|(col, val)| bucket.get(col) == Some(val))
    }
}

trait BoundParser: Sized {
    fn parse_bound(s: &str) -> Result<Self, String>;
}

impl BoundParser for f64 {
    fn parse_bound(s: &str) -> Result<Self, String> {
        f64::from_str(s).map_err(|e| e.to_string())
    }
}

impl BoundParser for usize {
    fn parse_bound(s: &str) -> Result<Self, String> {
        usize::from_str(s).map_err(|e| e.to_string())
    }
}

#[derive(Debug)]
struct ParsedConstraint<T> {
    columns: HashMap<String, String>,
    lower_bound: Option<T>,
    upper_bound: Option<T>,
}

fn parse_constraint<T: BoundParser + Clone>(s: &str) -> Result<ParsedConstraint<T>, String> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.is_empty() {
        return Err("Constraint must have at least one term".to_string());
    }

    let mut columns = HashMap::new();
    let mut lower_bound = None;
    let mut upper_bound = None;
    let mut i = 0;

    // Parse key-value pairs until we hit bounds
    while i < parts.len() {
        if parts[i].starts_with(">=") || parts[i].starts_with("<=") || parts[i] == "=" {
            break;
        }

        let kv: Vec<&str> = parts[i].split(':').collect();
        if kv.len() != 2 {
            return Err(format!("Invalid key:value pair: {}", parts[i]));
        }

        columns.insert(kv[0].to_string(), kv[1].to_string());
        i += 1;
    }

    // Parse bounds
    while i < parts.len() {
        match parts[i] {
            ">=" => {
                i += 1;
                if i >= parts.len() {
                    return Err("Missing value after >=".to_string());
                }
                lower_bound = Some(
                    T::parse_bound(parts[i]).map_err(|e| format!("Invalid lower bound: {}", e))?,
                );
            }
            "<=" => {
                i += 1;
                if i >= parts.len() {
                    return Err("Missing value after <=".to_string());
                }
                upper_bound = Some(
                    T::parse_bound(parts[i]).map_err(|e| format!("Invalid upper bound: {}", e))?,
                );
            }
            "=" => {
                i += 1;
                if i >= parts.len() {
                    return Err("Missing value after =".to_string());
                }
                let value =
                    T::parse_bound(parts[i]).map_err(|e| format!("Invalid bound: {}", e))?;
                lower_bound = Some(value.clone());
                upper_bound = Some(value);
            }
            _ => return Err(format!("Unexpected token: {}", parts[i])),
        }
        i += 1;
    }

    if columns.is_empty() {
        return Err("Constraint must have at least one coefficient".to_string());
    }

    Ok(ParsedConstraint {
        columns,
        lower_bound,
        upper_bound,
    })
}

fn constraint_to_string<T: Display>(
    columns: &HashMap<String, String>,
    lower_bound: Option<T>,
    upper_bound: Option<T>,
) -> String {
    let mut result = String::new();

    // Join columns with spaces, no trailing space
    let mut keys: Vec<_> = columns.keys().collect();
    keys.sort();
    let coeff_str: String = keys
        .iter()
        .map(|k| format!("{}:{}", k, columns.get(*k).unwrap()))
        .collect::<Vec<_>>()
        .join(" ");

    result.push_str(&coeff_str);

    // Add bounds only if columns exist
    if !coeff_str.is_empty() {
        if let Some(lower_bound) = lower_bound {
            result.push_str(&format!(" >= {}", lower_bound));
        }
        if let Some(upper_bound) = upper_bound {
            result.push_str(&format!(" <= {}", upper_bound));
        }
    }

    result
}

#[derive(Debug, Clone)]
pub struct FractionalConstraint {
    columns: HashMap<String, String>,
    lower_bound: Option<f64>,
    upper_bound: Option<f64>,
}

impl Constraint<f64> for FractionalConstraint {
    fn columns(&self) -> &HashMap<String, String> {
        &self.columns
    }

    fn lower_bound(&self) -> Option<f64> {
        self.lower_bound
    }

    fn upper_bound(&self) -> Option<f64> {
        self.upper_bound
    }
}

impl FromStr for FractionalConstraint {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let parsed = parse_constraint::<f64>(s)?;
        Ok(FractionalConstraint {
            columns: parsed.columns,
            lower_bound: parsed.lower_bound,
            upper_bound: parsed.upper_bound,
        })
    }
}

impl Display for FractionalConstraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = constraint_to_string(&self.columns, self.lower_bound, self.upper_bound);
        write!(f, "{}", s)
    }
}

impl FractionalConstraint {
    /// Converts a fractional constraint to an absolute constraint by multiplying bounds by total.
    /// Negative bounds or bounds that would result in negative values will be clamped to 0.
    ///
    /// # Arguments
    /// * `total` - Value to multiply bounds by
    pub fn to_absolute(&self, total: usize) -> AbsoluteConstraint {
        let lower_bound = self.lower_bound.map(|x| {
            let val = (x * total as f64).round() as i64;
            if val < 0 {
                0
            } else {
                val as usize
            }
        });

        let upper_bound = self.upper_bound.map(|x| {
            let val = (x * total as f64).round() as i64;
            if val < 0 {
                0
            } else {
                val as usize
            }
        });

        AbsoluteConstraint {
            columns: self.columns.clone(),
            lower_bound,
            upper_bound,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AbsoluteConstraint {
    columns: HashMap<String, String>,
    lower_bound: Option<usize>,
    upper_bound: Option<usize>,
}

impl Constraint<usize> for AbsoluteConstraint {
    fn columns(&self) -> &HashMap<String, String> {
        &self.columns
    }

    fn lower_bound(&self) -> Option<usize> {
        self.lower_bound
    }

    fn upper_bound(&self) -> Option<usize> {
        self.upper_bound
    }
}

impl FromStr for AbsoluteConstraint {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let parsed = parse_constraint::<usize>(s)?;
        Ok(AbsoluteConstraint {
            columns: parsed.columns,
            lower_bound: parsed.lower_bound,
            upper_bound: parsed.upper_bound,
        })
    }
}

impl Display for AbsoluteConstraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = constraint_to_string(&self.columns, self.lower_bound, self.upper_bound);
        write!(f, "{}", s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("x:1 >= 0", 
        vec![("x", "1")], 
        Some(0.0),
        None)]
    #[case("x:1 y:2 <= 5", 
        vec![("x", "1"), ("y", "2")], 
        None,
        Some(5.0))]
    #[case("x:1 y:-2 z:3 = 10", 
        vec![("x", "1"), ("y", "-2"), ("z", "3")], 
        Some(10.0),
        Some(10.0))]
    #[case("x:1.5 y:0.5 >= -1 <= 1", 
        vec![("x", "1.5"), ("y", "0.5")], 
        Some(-1.0),
        Some(1.0))]
    #[case("col1:val1 col2:val2 >= -1 <= 1", 
        vec![("col1", "val1"), ("col2", "val2")], 
        Some(-1.0),
        Some(1.0))]
    fn test_valid_constraints(
        #[case] input: &str,
        #[case] expected_coeffs: Vec<(&str, &str)>,
        #[case] expected_lower: Option<f64>,
        #[case] expected_upper: Option<f64>,
    ) {
        let constraint = FractionalConstraint::from_str(input).unwrap();

        let expected_coeffs: HashMap<String, String> = expected_coeffs
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();

        assert_eq!(constraint.columns, expected_coeffs);
        assert_eq!(constraint.lower_bound, expected_lower);
        assert_eq!(constraint.upper_bound, expected_upper);
    }

    #[rstest]
    #[case("", "Constraint must have at least one term")]
    #[case("x", "Invalid key:value pair: x")]
    #[case("x:1 >=", "Missing value after >=")]
    #[case("x:1 <= foo", "Invalid upper bound: invalid float literal")]
    #[case("x:1 y", "Invalid key:value pair: y")]
    #[case("x:1 ?", "Invalid key:value pair: ?")]
    #[case(
        "col1:hard:value col2:soft:value >= -1 <= 1",
        "Invalid key:value pair: col1:hard:value"
    )]
    fn test_invalid_constraints(#[case] input: &str, #[case] expected_error: &str) {
        let result = FractionalConstraint::from_str(input);
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), expected_error);
    }

    #[rstest]
    #[case(
        HashMap::from([("x".to_string(), "1".to_string())]),
        Some(0.0),
        None,
        "x:1 >= 0"
    )]
    #[case(
        HashMap::from([("x".to_string(), "1".to_string()), ("y".to_string(), "2".to_string())]),
        None,
        Some(5.0),
        "x:1 y:2 <= 5"
    )]
    #[case(
        HashMap::from([("x".to_string(), "1".to_string())]),
        Some(-1.0),
        Some(1.0),
        "x:1 >= -1 <= 1"
    )]
    #[case(
        HashMap::from([
            ("col1".to_string(), "val1".to_string()),
            ("col2".to_string(), "val2".to_string())
        ]),
        None,
        None,
        "col1:val1 col2:val2"
    )]
    fn test_to_string(
        #[case] columns: HashMap<String, String>,
        #[case] lower_bound: Option<f64>,
        #[case] upper_bound: Option<f64>,
        #[case] expected: &str,
    ) {
        let constraint = FractionalConstraint {
            columns,
            lower_bound,
            upper_bound,
        };
        assert_eq!(constraint.to_string(), expected);
    }

    #[rstest]
    #[case("x:1 >= 0", 
        vec![("x", "1")], 
        Some(0),
        None)]
    #[case("x:1 y:2 <= 5", 
        vec![("x", "1"), ("y", "2")], 
        None,
        Some(5))]
    #[case("x:1 y:2 z:3 = 10", 
        vec![("x", "1"), ("y", "2"), ("z", "3")], 
        Some(10),
        Some(10))]
    #[case("x:1 y:2 >= 1 <= 10", 
        vec![("x", "1"), ("y", "2")], 
        Some(1),
        Some(10))]
    #[case("col1:val1 col2:val2 >= 5 <= 15", 
        vec![("col1", "val1"), ("col2", "val2")], 
        Some(5),
        Some(15))]
    fn test_valid_absolute_constraints(
        #[case] input: &str,
        #[case] expected_coeffs: Vec<(&str, &str)>,
        #[case] expected_lower: Option<usize>,
        #[case] expected_upper: Option<usize>,
    ) {
        let constraint = AbsoluteConstraint::from_str(input).unwrap();

        let expected_coeffs: HashMap<String, String> = expected_coeffs
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();

        assert_eq!(constraint.columns, expected_coeffs);
        assert_eq!(constraint.lower_bound, expected_lower);
        assert_eq!(constraint.upper_bound, expected_upper);
    }

    #[rstest]
    #[case("", "Constraint must have at least one term")]
    #[case("x", "Invalid key:value pair: x")]
    #[case("x:1 >=", "Missing value after >=")]
    #[case("x:1 <= foo", "Invalid upper bound: invalid digit found in string")]
    #[case("x:1 y", "Invalid key:value pair: y")]
    #[case("x:1 ?", "Invalid key:value pair: ?")]
    #[case("x:1 >= -1", "Invalid lower bound: invalid digit found in string")]
    #[case(
        "col1:hard:value col2:soft:value >= 5 <= 15",
        "Invalid key:value pair: col1:hard:value"
    )]
    fn test_invalid_absolute_constraints(#[case] input: &str, #[case] expected_error: &str) {
        let result = AbsoluteConstraint::from_str(input);
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), expected_error);
    }

    #[rstest]
    #[case(
        HashMap::from([("x".to_string(), "1".to_string())]),
        Some(0),
        None,
        "x:1 >= 0"
    )]
    #[case(
        HashMap::from([("x".to_string(), "1".to_string()), ("y".to_string(), "2".to_string())]),
        None,
        Some(5),
        "x:1 y:2 <= 5"
    )]
    #[case(
        HashMap::from([("x".to_string(), "1".to_string())]),
        Some(1),
        Some(10),
        "x:1 >= 1 <= 10"
    )]
    #[case(
        HashMap::from([
            ("col1".to_string(), "val1".to_string()),
            ("col2".to_string(), "val2".to_string())
        ]),
        None,
        None,
        "col1:val1 col2:val2"
    )]
    fn test_absolute_constraint_to_string(
        #[case] columns: HashMap<String, String>,
        #[case] lower_bound: Option<usize>,
        #[case] upper_bound: Option<usize>,
        #[case] expected: &str,
    ) {
        let constraint = AbsoluteConstraint {
            columns,
            lower_bound,
            upper_bound,
        };
        assert_eq!(constraint.to_string(), expected);
    }

    #[test]
    fn test_bound_parser_f64() {
        assert_eq!(f64::parse_bound("1.5").unwrap(), 1.5);
        assert_eq!(f64::parse_bound("-1.5").unwrap(), -1.5);
        assert!(f64::parse_bound("invalid").is_err());
    }

    #[test]
    fn test_bound_parser_usize() {
        assert_eq!(usize::parse_bound("42").unwrap(), 42);
        assert!(usize::parse_bound("-1").is_err());
        assert!(usize::parse_bound("1.5").is_err());
        assert!(usize::parse_bound("invalid").is_err());
    }

    #[rstest]
    #[case("x:1 y:2", HashMap::from([("x".to_string(), "1".to_string()), ("y".to_string(), "2".to_string())]), None, None)]
    #[case("x:1 >= 5", HashMap::from([("x".to_string(), "1".to_string())]), Some(5), None)]
    #[case("x:1 <= 10", HashMap::from([("x".to_string(), "1".to_string())]), None, Some(10))]
    #[case("x:1 = 7", HashMap::from([("x".to_string(), "1".to_string())]), Some(7), Some(7))]
    fn test_parse_constraint_usize(
        #[case] input: &str,
        #[case] expected_columns: HashMap<String, String>,
        #[case] expected_lower: Option<usize>,
        #[case] expected_upper: Option<usize>,
    ) {
        let result = parse_constraint::<usize>(input).unwrap();
        assert_eq!(result.columns, expected_columns);
        assert_eq!(result.lower_bound, expected_lower);
        assert_eq!(result.upper_bound, expected_upper);
    }

    #[rstest]
    #[case("x:1 y:2", HashMap::from([("x".to_string(), "1".to_string()), ("y".to_string(), "2".to_string())]), None, None)]
    #[case("x:1 >= -1.5", HashMap::from([("x".to_string(), "1".to_string())]), Some(-1.5), None)]
    #[case("x:1 <= 10.5", HashMap::from([("x".to_string(), "1".to_string())]), None, Some(10.5))]
    #[case("x:1 = 7.5", HashMap::from([("x".to_string(), "1".to_string())]), Some(7.5), Some(7.5))]
    fn test_parse_constraint_f64(
        #[case] input: &str,
        #[case] expected_columns: HashMap<String, String>,
        #[case] expected_lower: Option<f64>,
        #[case] expected_upper: Option<f64>,
    ) {
        let result = parse_constraint::<f64>(input).unwrap();
        assert_eq!(result.columns, expected_columns);
        assert_eq!(result.lower_bound, expected_lower);
        assert_eq!(result.upper_bound, expected_upper);
    }

    #[rstest]
    #[case("")]
    #[case("invalid")]
    #[case("x:1:2")]
    #[case("x:1 >=")]
    #[case("x:1 >= invalid")]
    #[case("x:1 invalid 5")]
    fn test_parse_constraint_errors(#[case] input: &str) {
        assert!(parse_constraint::<f64>(input).is_err());
        assert!(parse_constraint::<usize>(input).is_err());
    }

    #[test]
    fn test_constraint_to_string() {
        let columns = HashMap::from([
            ("x".to_string(), "1".to_string()),
            ("y".to_string(), "2".to_string()),
        ]);

        assert_eq!(
            constraint_to_string(&columns, Some(1.5), Some(2.5)),
            "x:1 y:2 >= 1.5 <= 2.5"
        );

        assert_eq!(
            constraint_to_string(&columns, None, Some(2.5)),
            "x:1 y:2 <= 2.5"
        );

        assert_eq!(
            constraint_to_string(&columns, Some(1.5), None),
            "x:1 y:2 >= 1.5"
        );

        assert_eq!(constraint_to_string::<f64>(&columns, None, None), "x:1 y:2");
    }

    #[rstest]
    #[case(Some(0.3), None, 100, Some(30), None)]
    #[case(None, Some(0.7), 100, None, Some(70))]
    #[case(Some(0.3), Some(0.7), 100, Some(30), Some(70))]
    #[case(Some(-0.1), Some(0.7), 100, Some(0), Some(70))]
    #[case(Some(0.3), Some(-0.7), 100, Some(30), Some(0))]
    #[case(Some(0.333), Some(0.666), 1000, Some(333), Some(666))]
    fn test_to_absolute(
        #[case] lower: Option<f64>,
        #[case] upper: Option<f64>,
        #[case] total: usize,
        #[case] expected_lower: Option<usize>,
        #[case] expected_upper: Option<usize>,
    ) {
        let columns = HashMap::from([("x".to_string(), "1".to_string())]);
        let frac = FractionalConstraint {
            columns: columns.clone(),
            lower_bound: lower,
            upper_bound: upper,
        };

        let abs = frac.to_absolute(total);
        assert_eq!(abs.columns, columns);
        assert_eq!(abs.lower_bound, expected_lower);
        assert_eq!(abs.upper_bound, expected_upper);
    }

    #[test]
    fn test_to_absolute_equality() {
        let columns = HashMap::from([("x".to_string(), "1".to_string())]);
        let frac = FractionalConstraint {
            columns,
            lower_bound: Some(0.5),
            upper_bound: Some(0.5),
        };

        let abs = frac.to_absolute(100);
        assert_eq!(abs.lower_bound, Some(50));
        assert_eq!(abs.upper_bound, Some(50));
        assert!(abs.is_equality());
    }

    #[rstest]
    fn test_applies_to_bucket() {
        // Test FractionalConstraint
        let frac_constraint = FractionalConstraint {
            columns: HashMap::from([
                ("col1".to_string(), "val1".to_string()),
                ("col2".to_string(), "val2".to_string()),
            ]),
            lower_bound: Some(0.5),
            upper_bound: Some(1.0),
        };

        // Test AbsoluteConstraint
        let abs_constraint = AbsoluteConstraint {
            columns: HashMap::from([
                ("col1".to_string(), "val1".to_string()),
                ("col2".to_string(), "val2".to_string()),
            ]),
            lower_bound: Some(5),
            upper_bound: Some(10),
        };

        // Test cases for both constraint types
        let test_cases = vec![
            // Empty bucket should match any constraint
            (Bucket::default(), false),
            // Full match
            (
                Bucket::from(vec![
                    ("col1".to_string(), Some("val1".to_string())),
                    ("col2".to_string(), Some("val2".to_string())),
                ]),
                true,
            ),
            // Partial match with correct values
            (
                Bucket::from(vec![("col1".to_string(), Some("val1".to_string()))]),
                true,
            ),
            // Partial match with null value
            (
                Bucket::from(vec![
                    ("col1".to_string(), Some("val1".to_string())),
                    ("col2".to_string(), None),
                ]),
                true,
            ),
            // Match with differing value
            (
                Bucket::from(vec![
                    ("col1".to_string(), Some("wrong".to_string())),
                    ("col2".to_string(), Some("val2".to_string())),
                ]),
                true,
            ),
            // Still matches even though there are extra columns
            (
                Bucket::from(vec![
                    ("col1".to_string(), Some("val1".to_string())),
                    ("col2".to_string(), Some("val2".to_string())),
                    ("col3".to_string(), Some("val3".to_string())),
                ]),
                true,
            ),
            // Non-match due to wrong column
            (
                Bucket::from(vec![("wrong_col".to_string(), Some("val1".to_string()))]),
                false,
            ),
        ];

        // Test both constraint types with all test cases
        for (bucket, expected) in test_cases {
            assert_eq!(
                frac_constraint.applies_to_bucket(&bucket),
                expected,
                "FractionalConstraint failed for bucket: {:?}",
                bucket
            );
            assert_eq!(
                abs_constraint.applies_to_bucket(&bucket),
                expected,
                "AbsoluteConstraint failed for bucket: {:?}",
                bucket
            );
        }
    }

    #[test]
    fn test_satisfied_by_bucket() {
        let constraint = FractionalConstraint {
            columns: HashMap::from([
                ("col1".to_string(), "val1".to_string()),
                ("col2".to_string(), "val2".to_string()),
            ]),
            lower_bound: Some(0.5),
            upper_bound: Some(1.0),
        };

        // Test cases
        let test_cases = vec![
            // Empty bucket should not satisfy
            (Bucket::default(), false),
            // Full match with exact values
            (
                Bucket::from(vec![
                    ("col1".to_string(), Some("val1".to_string())),
                    ("col2".to_string(), Some("val2".to_string())),
                ]),
                true,
            ),
            // Partial match (missing col2) should not satisfy
            (
                Bucket::from(vec![("col1".to_string(), Some("val1".to_string()))]),
                false,
            ),
            // Wrong value should not satisfy
            (
                Bucket::from(vec![
                    ("col1".to_string(), Some("wrong".to_string())),
                    ("col2".to_string(), Some("val2".to_string())),
                ]),
                false,
            ),
            // Null value should not satisfy
            (
                Bucket::from(vec![
                    ("col1".to_string(), Some("val1".to_string())),
                    ("col2".to_string(), None),
                ]),
                false,
            ),
            // Extra columns with correct required values should satisfy
            (
                Bucket::from(vec![
                    ("col1".to_string(), Some("val1".to_string())),
                    ("col2".to_string(), Some("val2".to_string())),
                    ("col3".to_string(), Some("val3".to_string())),
                ]),
                true,
            ),
        ];

        for (bucket, expected) in test_cases {
            assert_eq!(
                constraint.satisfied_by_bucket(&bucket),
                expected,
                "Failed for bucket: {:?}",
                bucket
            );
        }
    }
}
