use {
    crate::dump::{Error, Result},
    gluesql_core::{
        data::Value,
        error::Error as CoreError,
        executor::FetchError,
        params,
        prelude::{Glue, Payload},
        store::{GStore, GStoreMut, Planner},
    },
};

const PREFIX: &str = "__gluesql_team_";

pub(crate) const BASE: &str = "base";

pub(crate) const WRITING: &str = "writing";

pub(crate) fn is_internal(table_name: &str) -> bool {
    table_name.starts_with(PREFIX)
}

pub(crate) fn create<T: GStore + GStoreMut + Planner>(glue: &mut Glue<T>) -> Result<()> {
    glue.execute(
        "CREATE TABLE IF NOT EXISTS __gluesql_team_meta (
            name TEXT PRIMARY KEY,
            value TEXT NOT NULL
        )",
    )?;

    Ok(())
}

pub(crate) fn get<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    name: &str,
) -> Result<Option<String>> {
    let found = glue.execute_with_params(
        "SELECT value FROM __gluesql_team_meta WHERE name = $1",
        params![name],
    );

    let value = match found {
        Ok(mut payloads) => match payloads.pop() {
            Some(Payload::Select { mut rows, .. }) => rows.pop().and_then(|mut row| row.pop()),
            _ => return Err(unexpected()),
        },
        Err(CoreError::Fetch(FetchError::TableNotFound(_))) => None,
        Err(error) => return Err(error.into()),
    };

    match value {
        Some(Value::Str(text)) => Ok(Some(text)),
        Some(_) => Err(unexpected()),
        None => Ok(None),
    }
}

pub(crate) fn set<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    name: &str,
    value: &str,
) -> Result<()> {
    glue.execute_with_params(
        "DELETE FROM __gluesql_team_meta WHERE name = $1;
         INSERT INTO __gluesql_team_meta VALUES ($1, $2);",
        params![name, value],
    )?;

    Ok(())
}

pub(crate) fn delete<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    name: &str,
) -> Result<()> {
    glue.execute_with_params(
        "DELETE FROM __gluesql_team_meta WHERE name = $1",
        params![name],
    )?;

    Ok(())
}

fn unexpected() -> Error {
    Error::new("team: unexpected content in an internal table")
}
