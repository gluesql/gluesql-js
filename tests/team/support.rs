#![allow(dead_code)]

use {
    gluesql_core::{
        data::{Key, Schema, Value},
        error::{Error, Result},
        prelude::{Glue, Payload},
        store::{
            AlterTable, CustomFunction, CustomFunctionMut, Index, IndexMut, Metadata, NativeQuery,
            Planner, RowIter, ScanColumns, Store, StoreMut, Transaction,
        },
    },
    gluesql_js::team::Execution,
    gluesql_redb_storage::RedbStorage,
    std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicUsize, Ordering},
    },
};

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

fn next_id() -> usize {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "gluesql-js-team-{}-{}",
            std::process::id(),
            next_id()
        ));
        fs::create_dir_all(&path).unwrap();

        Self(path)
    }

    pub fn file(&self) -> PathBuf {
        self.0.join(format!("{}.redb", next_id()))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub const STOPPED: &str = "client stopped";

pub struct Stoppable {
    inner: RedbStorage,
    path: PathBuf,
    pub writes: usize,
    pub stop_at: Option<usize>,
    pub left_on_disk: Option<PathBuf>,
}

impl Stoppable {
    fn open(path: &Path) -> Self {
        Self {
            inner: RedbStorage::new(path).unwrap(),
            path: path.to_owned(),
            writes: 0,
            stop_at: None,
            left_on_disk: None,
        }
    }

    fn write(&mut self) -> Result<()> {
        self.writes += 1;

        if self.stop_at == Some(self.writes) {
            let copy = self.path.with_extension(format!("stopped-{}", next_id()));
            fs::copy(&self.path, &copy).unwrap();
            self.left_on_disk = Some(copy);

            return Err(Error::StorageMsg(STOPPED.to_owned()));
        }

        Ok(())
    }
}

impl Store for Stoppable {
    fn fetch_schema(&self, table_name: &str) -> Result<Option<Schema>> {
        self.inner.fetch_schema(table_name)
    }

    fn fetch_all_schemas(&self) -> Result<Vec<Schema>> {
        self.inner.fetch_all_schemas()
    }

    fn fetch_data(&self, table_name: &str, key: &Key) -> Result<Option<Vec<Value>>> {
        self.inner.fetch_data(table_name, key)
    }

    fn scan_data<'a>(&'a self, table_name: &str, columns: ScanColumns<'_>) -> Result<RowIter<'a>> {
        self.inner.scan_data(table_name, columns)
    }
}

impl StoreMut for Stoppable {
    fn insert_schema(&mut self, schema: &Schema) -> Result<()> {
        self.write()?;
        self.inner.insert_schema(schema)
    }

    fn delete_schema(&mut self, table_name: &str) -> Result<()> {
        self.write()?;
        self.inner.delete_schema(table_name)
    }

    fn append_data(&mut self, table_name: &str, rows: Vec<Vec<Value>>) -> Result<()> {
        self.write()?;
        self.inner.append_data(table_name, rows)
    }

    fn insert_data(&mut self, table_name: &str, rows: Vec<(Key, Vec<Value>)>) -> Result<()> {
        self.write()?;
        self.inner.insert_data(table_name, rows)
    }

    fn delete_data(&mut self, table_name: &str, keys: Vec<Key>) -> Result<()> {
        self.write()?;
        self.inner.delete_data(table_name, keys)
    }
}

impl Transaction for Stoppable {
    fn begin(&mut self, autocommit: bool) -> Result<bool> {
        self.inner.begin(autocommit)
    }

    fn rollback(&mut self) -> Result<()> {
        self.inner.rollback()
    }

    fn commit(&mut self) -> Result<()> {
        if let Err(error) = self.write() {
            // `RedbStorage` gives up its transaction when a commit fails.
            self.inner.rollback()?;

            return Err(error);
        }

        self.inner.commit()
    }
}

impl AlterTable for Stoppable {}
impl Index for Stoppable {}
impl IndexMut for Stoppable {}
impl Metadata for Stoppable {}
impl NativeQuery for Stoppable {}
impl CustomFunction for Stoppable {}
impl CustomFunctionMut for Stoppable {}
impl Planner for Stoppable {}

#[derive(Default)]
pub struct Remote {
    file: Option<(String, usize)>,
    versions: usize,
}

impl Remote {
    pub fn read(&self) -> Option<(String, String)> {
        self.file
            .as_ref()
            .map(|(body, version)| (body.clone(), version.to_string()))
    }

    pub fn version(&self) -> Option<String> {
        self.file.as_ref().map(|(_, version)| version.to_string())
    }

    pub fn write(&mut self, body: &str, expected: Option<&str>) -> Option<String> {
        if self.version().as_deref() != expected {
            return None;
        }

        self.versions += 1;
        self.file = Some((body.to_owned(), self.versions));

        self.version()
    }

    pub fn overwrite(&mut self, body: &str) {
        self.versions += 1;
        self.file = Some((body.to_owned(), self.versions));
    }
}

pub const HEADER: &str = "-- gluesql team database, format 1\n";

#[derive(Debug, PartialEq, Eq)]
pub enum Written {
    Unchanged,
    Accepted,
    Conflict,
    Unheard,
}

pub struct Client {
    pub name: String,
    pub path: PathBuf,
    pub glue: Glue<Stoppable>,
}

impl Drop for Client {
    fn drop(&mut self) {
        // Dropping a `RedbStorage` with an open transaction never returns.
        let _ = self.glue.storage.rollback();
    }
}

impl Client {
    pub fn new(dir: &TempDir, name: &str) -> Self {
        Self::open(name, &dir.file())
    }

    pub fn open(name: &str, path: &Path) -> Self {
        Self {
            name: name.to_owned(),
            path: path.to_owned(),
            glue: Glue::new(Stoppable::open(path)),
        }
    }

    pub fn restart(&mut self) {
        let left = self.glue.storage.left_on_disk.take().unwrap();

        *self = Self::open(&self.name, &left);
    }

    pub fn stopped(&self) -> bool {
        self.glue.storage.left_on_disk.is_some()
    }

    pub fn try_write(
        &mut self,
        remote: &mut Remote,
        sql: &str,
        hear_answer: bool,
    ) -> gluesql_js::dump::Result<Written> {
        let write = match gluesql_js::team::execute(&mut self.glue, sql)? {
            Execution::Done(_) => return Ok(Written::Unchanged),
            Execution::Pending(write) => write,
        };

        match remote.write(&write.file, write.base.as_deref()) {
            Some(version) if hear_answer => {
                gluesql_js::team::commit_write(&mut self.glue, &version)?;

                Ok(Written::Accepted)
            }
            Some(_) => {
                gluesql_js::team::abort_write(&mut self.glue)?;

                Ok(Written::Unheard)
            }
            None => {
                gluesql_js::team::abort_write(&mut self.glue)?;
                self.refresh(remote)?;

                Ok(Written::Conflict)
            }
        }
    }

    pub fn write(&mut self, remote: &mut Remote, sql: &str) -> Written {
        self.try_write(remote, sql, true)
            .unwrap_or_else(|error| panic!("{}: {sql}: {error}", self.name))
    }

    pub fn refresh(&mut self, remote: &Remote) -> gluesql_js::dump::Result<()> {
        match remote.read() {
            Some((file, version))
                if gluesql_js::team::base(&mut self.glue)?.as_ref() != Some(&version) =>
            {
                gluesql_js::team::load(&mut self.glue, &file, &version)
            }
            _ => Ok(()),
        }
    }

    pub fn rows(&mut self, sql: &str) -> Vec<Vec<Value>> {
        match self.glue.execute(sql).unwrap().pop() {
            Some(Payload::Select { rows, .. }) => rows,
            other => panic!("{sql}: not a SELECT: {other:?}"),
        }
    }

    pub fn column(&mut self, sql: &str) -> Vec<String> {
        self.rows(sql)
            .into_iter()
            .map(|mut row| match row.remove(0) {
                Value::Str(text) => text,
                Value::I64(number) => number.to_string(),
                other => panic!("{sql}: unexpected {other:?}"),
            })
            .collect()
    }

    pub fn file(&mut self) -> String {
        let tables = gluesql_js::dump::dump_tables(&mut self.glue.storage, true, |table_name| {
            !table_name.starts_with("__gluesql_team_")
        })
        .unwrap();

        format!("{HEADER}{tables}")
    }

    pub fn everything(&mut self) -> String {
        gluesql_js::dump::dump(&mut self.glue.storage, true).unwrap()
    }
}
