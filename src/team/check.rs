use {
    super::state,
    crate::dump::{self, Error, Result},
    gluesql_core::plan::{AlterTableOperationPlan, StatementPlan},
};

const HEADER: &str = "-- gluesql team database, format ";
const FORMAT: u32 = 1;

pub(crate) fn file(dump: &str) -> String {
    format!("{HEADER}{FORMAT}\n{dump}")
}

pub(crate) fn dump_of(file: &str) -> Result<&str> {
    let unrecognized = || Error::new("team: the remote file is not a team database");

    let (format, dump) = file
        .strip_prefix(HEADER)
        .ok_or_else(unrecognized)?
        .split_once('\n')
        .ok_or_else(unrecognized)?;

    match format.trim_end().parse::<u32>() {
        Ok(FORMAT) => Ok(dump),
        Ok(newer) if newer > FORMAT => Err(Error::new(format!(
            "team: the remote file has format {newer}, and this version reads format {FORMAT}; \
             a newer version of gluesql wrote it"
        ))),
        _ => Err(unrecognized()),
    }
}

pub(crate) fn is_write(statement: &StatementPlan) -> bool {
    !matches!(
        statement,
        StatementPlan::Query(_)
            | StatementPlan::ShowColumns { .. }
            | StatementPlan::ShowVariable(_)
            | StatementPlan::ShowIndexes(_)
    )
}

pub(crate) fn unit(statements: &[StatementPlan]) -> Result<()> {
    for statement in statements {
        match statement {
            StatementPlan::StartTransaction | StatementPlan::Commit | StatementPlan::Rollback => {
                return Err(Error::new(
                    "team: BEGIN, COMMIT and ROLLBACK are not accepted; the statements of one \
                     call already run in one transaction",
                ));
            }
            StatementPlan::CreateFunction { .. } | StatementPlan::DropFunction { .. } => {
                return Err(Error::new(
                    "team: CREATE FUNCTION and DROP FUNCTION are not accepted; the remote file \
                     carries tables only",
                ));
            }
            _ => {}
        }

        internal_table(statement, "is an internal table")?;
    }

    Ok(())
}

pub(crate) fn snapshot(statements: &[StatementPlan]) -> Result<()> {
    if !dump::writes_only_to_created_tables(statements) {
        return Err(Error::new(
            "team: the remote file is not a dump; only CREATE TABLE, and INSERT or CREATE INDEX \
             on a table it creates, are accepted",
        ));
    }

    statements.iter().try_for_each(|statement| {
        internal_table(statement, "is internal, and the remote file writes to it")
    })
}

fn internal_table(statement: &StatementPlan, problem: &str) -> Result<()> {
    match written_tables(statement)
        .into_iter()
        .find(|table_name| state::is_internal(table_name))
    {
        Some(table_name) => Err(Error::new(format!("team: {table_name} {problem}"))),
        None => Ok(()),
    }
}

fn written_tables(statement: &StatementPlan) -> Vec<&str> {
    match statement {
        StatementPlan::Insert { table_name, .. }
        | StatementPlan::Update { table_name, .. }
        | StatementPlan::Delete { table_name, .. }
        | StatementPlan::CreateIndex { table_name, .. }
        | StatementPlan::DropIndex { table_name, .. } => vec![table_name],
        StatementPlan::AlterTable {
            name,
            operation: AlterTableOperationPlan::RenameTable { table_name },
        } => vec![name, table_name],
        StatementPlan::CreateTable { name, .. } | StatementPlan::AlterTable { name, .. } => {
            vec![name]
        }
        StatementPlan::DropTable { names, .. } => names.iter().map(String::as_str).collect(),
        _ => Vec::new(),
    }
}
