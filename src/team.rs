mod check;
mod state;

use {
    crate::dump::{self, Error, Result},
    gluesql_core::{
        ast::Statement,
        prelude::{Glue, Payload, parse, translate},
        store::{GStore, GStoreMut, Planner},
    },
    state::{BASE, WRITING},
};

#[derive(Debug)]
pub enum Execution {
    Done(Vec<Payload>),
    Pending(Write),
}

#[derive(Debug)]
pub struct Write {
    pub payloads: Vec<Payload>,
    pub file: String,
    pub base: Option<String>,
}

pub fn execute<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    sql: &str,
) -> Result<Execution> {
    not_writing(glue)?;

    let statements = parse_statements(sql)?;

    if !statements.iter().any(check::is_write) {
        return statements
            .into_iter()
            .map(|statement| Ok(glue.execute_stmt(statement.into())?))
            .collect::<Result<_>>()
            .map(Execution::Done);
    }

    check::unit(&statements)?;

    glue.storage.begin(false)?;

    match write(glue, statements) {
        Ok(Execution::Pending(write)) => Ok(Execution::Pending(write)),
        ended => {
            glue.storage.rollback()?;

            ended
        }
    }
}

fn write<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    statements: Vec<Statement>,
) -> Result<Execution> {
    let mut payloads = Vec::with_capacity(statements.len());
    let mut changed = false;

    for statement in statements {
        let skipped = match &statement {
            Statement::CreateTable {
                if_not_exists: true,
                name,
                ..
            } => glue.storage.fetch_schema(name)?.is_some(),
            _ => false,
        };
        let is_write = check::is_write(&statement);

        let payload = glue.execute_stmt(statement.into())?;

        changed |= is_write
            && !skipped
            && !matches!(
                payload,
                Payload::Insert(0)
                    | Payload::Update(0)
                    | Payload::Delete(0)
                    | Payload::DropTable(0)
            );
        payloads.push(payload);
    }

    if !changed {
        return Ok(Execution::Done(payloads));
    }

    state::create(glue)?;
    state::set(glue, WRITING, "1")?;

    let tables = shared_tables(glue, true)?;

    Ok(Execution::Pending(Write {
        payloads,
        file: check::file(&tables),
        base: state::get(glue, BASE)?,
    }))
}

pub fn dump<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    with_schema: bool,
) -> Result<String> {
    not_writing(glue)?;

    shared_tables(glue, with_schema)
}

fn shared_tables<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    with_schema: bool,
) -> Result<String> {
    dump::dump_tables(&mut glue.storage, with_schema, |table_name| {
        !state::is_internal(table_name)
    })
}

pub fn commit_write<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    version: &str,
) -> Result<()> {
    if !writing(glue)? {
        return Err(Error::new("team: no write is waiting for its upload"));
    }

    let committed = keep(glue, version);

    if committed.is_err() {
        glue.storage.rollback()?;
    }

    committed
}

fn keep<T: GStore + GStoreMut + Planner>(glue: &mut Glue<T>, version: &str) -> Result<()> {
    state::delete(glue, WRITING)?;
    state::set(glue, BASE, version)?;

    Ok(glue.storage.commit()?)
}

pub fn abort_write<T: GStore + GStoreMut + Planner>(glue: &mut Glue<T>) -> Result<()> {
    if writing(glue)? {
        glue.storage.rollback()?;
    }

    Ok(())
}

pub fn load<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    file: &str,
    version: &str,
) -> Result<()> {
    not_writing(glue)?;

    let statements = parse_statements(check::dump_of(file)?)?;
    check::snapshot(&statements)?;

    glue.storage.begin(false)?;

    match replace(glue, statements, version) {
        Ok(()) => Ok(glue.storage.commit()?),
        Err(error) => {
            glue.storage.rollback()?;

            Err(error)
        }
    }
}

fn replace<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    statements: Vec<Statement>,
    version: &str,
) -> Result<()> {
    state::create(glue)?;

    let mut schemas = glue.storage.fetch_all_schemas()?;
    schemas.retain(|schema| !state::is_internal(&schema.table_name));

    if state::get(glue, BASE)?.is_none() && !schemas.is_empty() {
        return Err(Error::new(
            "team: this database has tables that were never shared, and loading the remote file \
             would delete them; dump() them and start from an empty database",
        ));
    }

    for schema in schemas {
        // `delete_schema` skips the foreign key checks of `DROP TABLE`.
        glue.storage.delete_schema(&schema.table_name)?;
    }

    for statement in statements {
        glue.execute_stmt(statement.into())?;
    }

    state::set(glue, BASE, version)
}

fn parse_statements(sql: &str) -> Result<Vec<Statement>> {
    Ok(parse(sql)?
        .iter()
        .map(translate)
        .collect::<gluesql_core::error::Result<_>>()?)
}

pub fn base<T: GStore + GStoreMut + Planner>(glue: &mut Glue<T>) -> Result<Option<String>> {
    state::get(glue, BASE)
}

fn writing<T: GStore + GStoreMut + Planner>(glue: &mut Glue<T>) -> Result<bool> {
    Ok(state::get(glue, WRITING)?.is_some())
}

fn not_writing<T: GStore + GStoreMut + Planner>(glue: &mut Glue<T>) -> Result<()> {
    if writing(glue)? {
        return Err(Error::new(
            "team: a write is waiting for its upload; commit or abort it first",
        ));
    }

    Ok(())
}
