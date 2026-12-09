//! `sps agents`: guides for an AI agent working with sps from the command line.
//! The prose is written by hand; each `<!-- columns: table -->` line is filled
//! with that table's columns from `schema.sql` when the guide is printed, so
//! the column lists cannot fall behind the schema.

use std::path::Path;

use crate::handlers::types::SQLColumn;
use crate::store::{Store, sql};

/// The log bundle: which file fills which table, and how they relate.
pub const BUNDLE: &str = include_str!("bundle.md");
/// The Glowroot traces.
pub const GLOWROOT: &str = include_str!("glowroot.md");

const MARK: &str = "<!-- columns: ";

/// The guide with every column placeholder filled from an empty database built
/// from `schema.sql`.
pub fn render(guide: &str) -> Result<String, String> {
    let store = Store::init(None::<&Path>).map_err(|e| e.to_string())?;
    let cnx = store.get().map_err(|e| e.to_string())?;
    let mut out = String::with_capacity(guide.len() * 2);
    for line in guide.lines() {
        match placeholder(line) {
            Some(table) => {
                let columns = sql::get_table_columns(&cnx, table).map_err(|e| e.to_string())?;
                if columns.is_empty() {
                    return Err(format!(
                        "the guide lists table `{table}`, which schema.sql does not create"
                    ));
                }
                out.push_str(&columns_table(table, &columns));
            }
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    Ok(out)
}

fn placeholder(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix(MARK)?
        .strip_suffix("-->")
        .map(str::trim)
}

fn columns_table(table: &str, columns: &[SQLColumn]) -> String {
    let mut text =
        format!("Columns of `{table}`:\n\n| column | type | may be empty |\n| --- | --- | --- |\n");
    for column in columns {
        text.push_str(&format!(
            "| `{}` | {} | {} |\n",
            column.name,
            column.r#type,
            if column.nullable { "yes" } else { "no" }
        ));
    }
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn both_guides_render() {
        let bundle = render(BUNDLE).unwrap();
        assert!(bundle.contains("Columns of `cpumonitoring`"));
        assert!(!bundle.contains(MARK));
        let glowroot = render(GLOWROOT).unwrap();
        assert!(glowroot.contains("| `trace_key` | UBIGINT | no |"));
    }

    /// A new table without a section in one of the guides fails here.
    #[test]
    fn every_table_is_described_exactly_once() {
        let mut listed: HashMap<&str, usize> = HashMap::new();
        for line in BUNDLE.lines().chain(GLOWROOT.lines()) {
            if let Some(table) = placeholder(line) {
                *listed.entry(table).or_default() += 1;
            }
        }
        let store = Store::init(None::<&Path>).unwrap();
        let tables = sql::get_schema(&store.get().unwrap()).unwrap();
        for table in &tables {
            assert_eq!(
                listed.get(table.name.as_str()),
                Some(&1),
                "table `{}` must have exactly one columns line in the guides",
                table.name
            );
        }
        assert_eq!(
            listed.len(),
            tables.len(),
            "a guide lists a table that does not exist"
        );
    }

    #[test]
    fn a_table_the_schema_lacks_is_an_error() {
        let error = render("<!-- columns: no_such_table -->").unwrap_err();
        assert!(error.contains("no_such_table"));
    }
}
