#![cfg(all(not(target_arch = "wasm32"), feature = "redb"))]

mod simulation;
mod support;

use {
    gluesql_core::prelude::Payload,
    gluesql_js::team::{Execution, abort_write, base, commit_write, dump, execute, load},
    std::fs,
    support::{Client, HEADER, Remote, TempDir, Written},
};

const TASK: &str = "CREATE TABLE Task (id INTEGER PRIMARY KEY, title TEXT, done BOOLEAN)";

fn two_clients(dir: &TempDir, remote: &mut Remote) -> (Client, Client) {
    let mut a = Client::new(dir, "a");
    let mut b = Client::new(dir, "b");

    assert_eq!(a.write(remote, TASK), Written::Accepted);
    b.refresh(remote).unwrap();

    (a, b)
}

fn assert_same_as_remote(remote: &Remote, clients: &mut [&mut Client]) {
    let (file, version) = remote.read().unwrap();

    for client in clients {
        assert_eq!(client.file(), file, "{} differs", client.name);
        assert_eq!(
            base(&mut client.glue).unwrap().as_deref(),
            Some(version.as_str()),
            "{} is at another version",
            client.name
        );
    }
}

fn on_disk(dir: &TempDir, client: &Client) -> Client {
    let copy = dir.file();
    fs::copy(&client.path, &copy).unwrap();

    Client::open("copy", &copy)
}

const NONE: [&str; 0] = [];

#[test]
fn a_write_is_stored_only_once_the_remote_file_has_it() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let mut a = Client::new(&dir, "a");

    assert_eq!(a.write(&mut remote, TASK), Written::Accepted);

    let Execution::Pending(write) =
        execute(&mut a.glue, "INSERT INTO Task VALUES (1, 'write', FALSE)").unwrap()
    else {
        panic!("the write changes the database");
    };

    assert_eq!(write.payloads, [Payload::Insert(1)]);
    assert_eq!(write.base, remote.version());
    assert_eq!(
        write.file,
        format!(
            "{HEADER}{}\n{}\n",
            r#"CREATE TABLE "Task" ("id" INT NOT NULL PRIMARY KEY, "title" TEXT NULL, "done" BOOLEAN NULL);"#,
            r#"INSERT INTO "Task" ("id", "title", "done") VALUES (1, 'write', FALSE);"#,
        )
    );

    assert_eq!(on_disk(&dir, &a).column("SELECT id FROM Task"), NONE);

    let version = remote.write(&write.file, write.base.as_deref()).unwrap();
    commit_write(&mut a.glue, &version).unwrap();

    assert_eq!(on_disk(&dir, &a).column("SELECT id FROM Task"), ["1"]);
    assert_same_as_remote(&remote, &mut [&mut a]);
}

#[test]
fn a_write_on_a_copy_that_is_behind_is_undone_and_reported() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let (mut a, mut b) = two_clients(&dir, &mut remote);

    a.write(
        &mut remote,
        "INSERT INTO Task VALUES (1, 'one', TRUE), (2, 'two', FALSE)",
    );
    b.refresh(&remote).unwrap();

    a.write(&mut remote, "UPDATE Task SET done = TRUE WHERE id = 2");

    let clear = "DELETE FROM Task WHERE done = TRUE";
    assert_eq!(b.write(&mut remote, clear), Written::Conflict);

    assert_eq!(
        b.column("SELECT id FROM Task WHERE done = TRUE ORDER BY id"),
        ["1", "2"]
    );
    assert_same_as_remote(&remote, &mut [&mut a, &mut b]);

    assert_eq!(b.write(&mut remote, clear), Written::Accepted);
    a.refresh(&remote).unwrap();

    assert_eq!(a.column("SELECT id FROM Task"), NONE);
    assert_same_as_remote(&remote, &mut [&mut a, &mut b]);
}

#[test]
fn clients_that_loaded_the_remote_file_have_the_same_tables() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let (mut a, mut b) = two_clients(&dir, &mut remote);
    let mut c = Client::new(&dir, "c");

    a.write(&mut remote, "INSERT INTO Task VALUES (1, 'from a', FALSE)");
    b.refresh(&remote).unwrap();
    b.write(&mut remote, "INSERT INTO Task VALUES (2, 'from b', FALSE)");
    b.write(&mut remote, "CREATE TABLE Tag (name TEXT PRIMARY KEY)");

    c.refresh(&remote).unwrap();
    c.write(&mut remote, "INSERT INTO Tag VALUES ('from c')");

    a.refresh(&remote).unwrap();
    b.refresh(&remote).unwrap();

    assert_same_as_remote(&remote, &mut [&mut a, &mut b, &mut c]);
    assert_eq!(
        a.column("SELECT title FROM Task ORDER BY id"),
        ["from a", "from b"]
    );
    assert_eq!(a.column("SELECT name FROM Tag"), ["from c"]);
}

#[test]
fn an_upload_whose_answer_was_lost_fails_the_write_without_running_it_twice() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let mut a = Client::new(&dir, "a");

    a.write(
        &mut remote,
        "CREATE TABLE Counter (id INTEGER PRIMARY KEY, n INTEGER);
         INSERT INTO Counter VALUES (1, 0);",
    );

    let increment = "UPDATE Counter SET n = n + 1 WHERE id = 1";

    assert_eq!(
        a.try_write(&mut remote, increment, false).unwrap(),
        Written::Unheard
    );

    assert_eq!(a.column("SELECT n FROM Counter"), ["0"]);

    a.refresh(&remote).unwrap();
    assert_eq!(a.column("SELECT n FROM Counter"), ["1"]);
    assert_same_as_remote(&remote, &mut [&mut a]);

    let mut b = Client::new(&dir, "b");
    b.refresh(&remote).unwrap();
    assert_eq!(
        b.try_write(&mut remote, increment, false).unwrap(),
        Written::Unheard
    );
    assert_eq!(b.write(&mut remote, increment), Written::Conflict);
    assert_eq!(b.column("SELECT n FROM Counter"), ["2"]);
}

#[test]
fn a_write_that_changes_nothing_needs_no_upload() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let (mut a, _) = two_clients(&dir, &mut remote);

    a.write(&mut remote, "INSERT INTO Task VALUES (1, 'one', FALSE)");
    let version = remote.version();

    for sql in [
        "CREATE TABLE IF NOT EXISTS Task (id INTEGER PRIMARY KEY, title TEXT, done BOOLEAN)",
        "UPDATE Task SET done = TRUE WHERE id = 99",
        "DELETE FROM Task WHERE done = TRUE",
        "DROP TABLE IF EXISTS Missing",
        "INSERT INTO Task SELECT id + 100, title, done FROM Task WHERE done = TRUE",
        "SELECT * FROM Task; SHOW TABLES;",
    ] {
        assert!(
            matches!(execute(&mut a.glue, sql), Ok(Execution::Done(_))),
            "{sql}"
        );
    }

    assert_eq!(remote.version(), version);

    assert_eq!(
        a.write(
            &mut remote,
            "CREATE TABLE IF NOT EXISTS Task (id INTEGER PRIMARY KEY);
             UPDATE Task SET done = TRUE;"
        ),
        Written::Accepted
    );
    assert_ne!(remote.version(), version);
}

#[test]
fn statements_a_team_database_cannot_take_are_rejected() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let (mut a, mut b) = two_clients(&dir, &mut remote);

    let before = a.everything();

    for (sql, expected) in [
        ("BEGIN;", "BEGIN, COMMIT and ROLLBACK"),
        (
            "INSERT INTO Task VALUES (9, 'x', FALSE); COMMIT;",
            "BEGIN, COMMIT and ROLLBACK",
        ),
        (
            "CREATE FUNCTION add_one(n INTEGER) RETURN n + 1;",
            "CREATE FUNCTION and DROP FUNCTION",
        ),
        (
            "DELETE FROM __gluesql_team_meta;",
            "__gluesql_team_meta is an internal table",
        ),
        (
            "CREATE TABLE __gluesql_team_extra (id INTEGER);",
            "__gluesql_team_extra is an internal table",
        ),
        (
            "ALTER TABLE Task RENAME TO __gluesql_team_task;",
            "__gluesql_team_task is an internal table",
        ),
        (
            r#"CREATE TABLE "a""b" ("c""d" INTEGER);"#,
            "cannot be written as SQL that parses back",
        ),
        (
            "INSERT INTO Task VALUES (1, 'one', FALSE);
             INSERT INTO Task VALUES (1, 'again', FALSE);",
            "duplicate entry",
        ),
    ] {
        let error = execute(&mut a.glue, sql).unwrap_err().to_string();

        assert!(error.contains(expected), "{sql}: {error}");
        assert_eq!(a.everything(), before, "{sql}");
    }

    assert_eq!(
        a.write(
            &mut remote,
            "INSERT INTO Task VALUES (1, CAST(GENERATE_UUID() AS TEXT), FALSE)"
        ),
        Written::Accepted
    );
    b.refresh(&remote).unwrap();
    assert_eq!(
        b.column("SELECT title FROM Task"),
        a.column("SELECT title FROM Task")
    );
}

#[test]
fn a_remote_file_that_cannot_be_loaded_changes_nothing() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let (mut a, mut b) = two_clients(&dir, &mut remote);

    a.write(&mut remote, "INSERT INTO Task VALUES (1, 'one', FALSE)");
    b.refresh(&remote).unwrap();

    let before = b.everything();
    let task = "CREATE TABLE Task (id INTEGER PRIMARY KEY);";

    for (file, expected) in [
        (task.to_owned(), "the remote file is not a team database"),
        (
            format!("-- gluesql team database, format one\n{task}"),
            "the remote file is not a team database",
        ),
        (
            format!("-- gluesql team database, format 2\n{task}"),
            "the remote file has format 2, and this version reads format 1",
        ),
        (
            format!("{HEADER}DROP TABLE Task;"),
            "the remote file is not a dump",
        ),
        (
            format!("{HEADER}{task} INSERT INTO Task VALUE (1);"),
            "parser",
        ),
        (
            format!("{HEADER}CREATE TABLE __gluesql_team_meta (name TEXT);"),
            "__gluesql_team_meta is internal, and the remote file writes to it",
        ),
        (
            format!("{HEADER}{task} INSERT INTO Task VALUES (1); INSERT INTO Task VALUES (1);"),
            "duplicate entry",
        ),
    ] {
        remote.overwrite(&file);

        let error = b.refresh(&remote).unwrap_err().to_string();

        assert!(error.contains(expected), "{file}: {error}");
        assert_eq!(b.everything(), before, "{file}");
    }

    remote.overwrite(&format!("{HEADER}{task}\nINSERT INTO Task VALUES (7);\n"));
    b.refresh(&remote).unwrap();
    assert_eq!(b.column("SELECT id FROM Task"), ["7"]);

    let mut plain = Client::new(&dir, "plain");
    let (file, _) = remote.read().unwrap();
    gluesql_js::dump::restore_or_drop_created(&mut plain.glue, &file).unwrap();
    assert_eq!(plain.column("SELECT id FROM Task"), ["7"]);
}

#[test]
fn tables_from_before_sharing_are_uploaded_and_never_deleted() {
    let dir = TempDir::new();
    let mut remote = Remote::default();

    let mut a = Client::new(&dir, "a");
    a.glue
        .execute(format!(
            "{TASK}; INSERT INTO Task VALUES (1, 'old', FALSE);"
        ))
        .unwrap();

    assert_eq!(
        a.write(&mut remote, "INSERT INTO Task VALUES (2, 'new', FALSE)"),
        Written::Accepted
    );

    let mut b = Client::new(&dir, "b");
    b.glue
        .execute("CREATE TABLE Draft (body TEXT); INSERT INTO Draft VALUES ('mine');")
        .unwrap();

    let before = b.everything();
    let never_shared = "has tables that were never shared";
    let error = b.refresh(&remote).unwrap_err().to_string();

    assert!(error.contains(never_shared), "{error}");
    assert_eq!(b.everything(), before);

    let error = b
        .try_write(&mut remote, "INSERT INTO Draft VALUES ('more')", true)
        .unwrap_err()
        .to_string();

    assert!(error.contains(never_shared), "{error}");
    assert_eq!(b.everything(), before);

    let mut c = Client::new(&dir, "c");
    c.refresh(&remote).unwrap();
    assert_eq!(
        c.column("SELECT title FROM Task ORDER BY id"),
        ["old", "new"]
    );
}

#[test]
fn a_dump_has_the_shared_tables_only_and_another_team_database_takes_it() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let (mut a, _) = two_clients(&dir, &mut remote);

    a.write(&mut remote, "INSERT INTO Task VALUES (1, 'one', FALSE)");

    let create = r#"CREATE TABLE "Task" ("id" INT NOT NULL PRIMARY KEY, "title" TEXT NULL, "done" BOOLEAN NULL);"#;
    let insert = r#"INSERT INTO "Task" ("id", "title", "done") VALUES (1, 'one', FALSE);"#;
    let tables = dump(&mut a.glue, true).unwrap();

    assert!(a.everything().contains("__gluesql_team_meta"));
    assert_eq!(tables, format!("{create}\n{insert}\n"));
    assert_eq!(dump(&mut a.glue, false).unwrap(), format!("{insert}\n"));

    let mut elsewhere = Remote::default();
    let mut moved = Client::new(&dir, "moved");

    assert_eq!(moved.write(&mut elsewhere, &tables), Written::Accepted);
    assert_eq!(moved.file(), a.file());
    assert_same_as_remote(&elsewhere, &mut [&mut moved]);
}

#[test]
fn the_steps_of_a_write_cannot_be_mixed_up() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let (mut a, mut b) = two_clients(&dir, &mut remote);

    let no_write = "team: no write is waiting for its upload";
    let version = base(&mut a.glue).unwrap();

    assert_eq!(
        commit_write(&mut a.glue, "9").unwrap_err().to_string(),
        no_write
    );
    abort_write(&mut a.glue).unwrap();
    assert_eq!(base(&mut a.glue).unwrap(), version);

    b.write(&mut remote, "INSERT INTO Task VALUES (1, 'b', FALSE)");

    let insert = "INSERT INTO Task VALUES (2, 'a', FALSE)";
    let waiting = "team: a write is waiting for its upload; commit or abort it first";
    let (file, newer) = remote.read().unwrap();

    assert!(matches!(
        execute(&mut a.glue, insert),
        Ok(Execution::Pending(_))
    ));

    for error in [
        execute(&mut a.glue, insert).unwrap_err(),
        execute(&mut a.glue, "SELECT * FROM Task").unwrap_err(),
        dump(&mut a.glue, true).unwrap_err(),
        load(&mut a.glue, &file, &newer).unwrap_err(),
    ] {
        assert_eq!(error.to_string(), waiting);
    }

    abort_write(&mut a.glue).unwrap();
    assert_eq!(a.column("SELECT id FROM Task"), NONE);
    assert_eq!(base(&mut a.glue).unwrap(), version);
    assert_eq!(
        commit_write(&mut a.glue, "9").unwrap_err().to_string(),
        no_write
    );

    load(&mut a.glue, &file, &newer).unwrap();
    assert_eq!(a.write(&mut remote, insert), Written::Accepted);
}
