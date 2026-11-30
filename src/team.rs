mod check;
mod state;

use {
    crate::dump::{self, Error, Result},
    gluesql_core::{
        plan::StatementPlan,
        prelude::{Glue, Payload},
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

    let statements = glue.plan(sql)?;

    if !statements.iter().any(check::is_write) {
        return statements
            .iter()
            .map(|statement| Ok(glue.execute_stmt(statement)?))
            .collect::<Result<_>>()
            .map(Execution::Done);
    }

    check::unit(&statements)?;

    glue.storage.begin(false)?;

    match write(glue, &statements) {
        Ok(Execution::Pending(write)) => Ok(Execution::Pending(write)),
        ended => {
            glue.storage.rollback()?;

            ended
        }
    }
}

fn write<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    statements: &[StatementPlan],
) -> Result<Execution> {
    let mut payloads = Vec::with_capacity(statements.len());
    let mut changed = false;

    for statement in statements {
        let skipped = match statement {
            StatementPlan::CreateTable {
                if_not_exists: true,
                name,
                ..
            } => glue.storage.fetch_schema(name)?.is_some(),
            _ => false,
        };

        let payload = glue.execute_stmt(statement)?;

        changed |= check::is_write(statement)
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

    let tables = dump::dump_tables(&mut glue.storage, true, |table_name| {
        !state::is_internal(table_name)
    })?;

    Ok(Execution::Pending(Write {
        payloads,
        file: check::file(&tables),
        base: state::get(glue, BASE)?,
    }))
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

    let tables = check::dump_of(file)?;

    glue.storage.begin(false)?;

    match replace(glue, tables, version) {
        Ok(()) => Ok(glue.storage.commit()?),
        Err(error) => {
            glue.storage.rollback()?;

            Err(error)
        }
    }
}

fn replace<T: GStore + GStoreMut + Planner>(
    glue: &mut Glue<T>,
    tables: &str,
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

    // Planned only now: planning validates against the tables that exist.
    let statements = glue.plan(tables)?;
    check::snapshot(&statements)?;

    for statement in &statements {
        glue.execute_stmt(statement)?;
    }

    state::set(glue, BASE, version)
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
