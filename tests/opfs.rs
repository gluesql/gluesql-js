#![cfg(all(target_arch = "wasm32", feature = "opfs"))]

wasm_bindgen_test_configure!(run_in_dedicated_worker);

use {
    gloo_utils::format::JsValueSerdeExt,
    gluesql_js::{Glue, load},
    serde_json::{Value as Json, json},
    wasm_bindgen::JsValue,
    wasm_bindgen_futures::JsFuture,
    wasm_bindgen_test::*,
};

async fn open(namespace: &str) -> Glue {
    load(Some(namespace.to_owned())).await.unwrap()
}

async fn run(glue: &mut Glue, sql: &str) -> Json {
    JsFuture::from(glue.query(sql.to_owned()))
        .await
        .unwrap()
        .into_serde()
        .unwrap()
}

#[wasm_bindgen_test]
async fn queries() {
    let mut glue = open("test-queries").await;

    let sql = "
        CREATE TABLE Foo (id INTEGER, name TEXT);
        INSERT INTO Foo VALUES (1, 'hello'), (2, 'worker');
        SELECT * FROM Foo ORDER BY id;
    ";
    let expected = json!([
        { "type": "CREATE TABLE" },
        { "type": "INSERT", "affected": 2 },
        {
            "type": "SELECT",
            "rows": [
                { "id": 1, "name": "hello" },
                { "id": 2, "name": "worker" },
            ],
        },
    ]);
    assert_eq!(run(&mut glue, sql).await, expected);
}

#[wasm_bindgen_test]
async fn error() {
    let mut glue = open("test-error").await;

    let error = JsFuture::from(glue.query("SELECT * FROM Missing".to_owned()))
        .await
        .unwrap_err();

    assert!(
        error
            .as_string()
            .unwrap()
            .contains("table not found: Missing")
    );
}

#[wasm_bindgen_test]
async fn join() {
    let mut glue = open("test-join").await;

    run(
        &mut glue,
        "
        CREATE TABLE Player (id INTEGER, name TEXT);
        CREATE TABLE Item (owner_id INTEGER, title TEXT);
        INSERT INTO Player VALUES (1, 'glue'), (2, 'sql');
        INSERT INTO Item VALUES (1, 'sword'), (1, 'shield'), (2, 'potion');
        ",
    )
    .await;

    let expected = json!([
        {
            "type": "SELECT",
            "rows": [
                { "name": "glue", "title": "shield" },
                { "name": "glue", "title": "sword" },
                { "name": "sql", "title": "potion" },
            ],
        },
    ]);
    assert_eq!(
        run(
            &mut glue,
            "
            SELECT Player.name AS name, Item.title AS title
            FROM Player
            JOIN Item ON Player.id = Item.owner_id
            ORDER BY name, title;
            ",
        )
        .await,
        expected
    );
}

#[wasm_bindgen_test]
async fn aggregate() {
    let mut glue = open("test-aggregate").await;

    run(
        &mut glue,
        "
        CREATE TABLE Sale (category TEXT, amount INTEGER);
        INSERT INTO Sale VALUES
            ('fruit', 100), ('fruit', 250), ('dairy', 80), ('dairy', 20), ('fruit', 50);
        ",
    )
    .await;

    let expected = json!([
        {
            "type": "SELECT",
            "rows": [
                { "category": "dairy", "cnt": 2, "total": 100 },
                { "category": "fruit", "cnt": 3, "total": 400 },
            ],
        },
    ]);
    assert_eq!(
        run(
            &mut glue,
            "
            SELECT category, COUNT(*) AS cnt, SUM(amount) AS total
            FROM Sale
            GROUP BY category
            ORDER BY category;
            ",
        )
        .await,
        expected
    );
}

#[wasm_bindgen_test]
async fn update() {
    let mut glue = open("test-update").await;

    run(
        &mut glue,
        "
        CREATE TABLE Foo (id INTEGER, name TEXT);
        INSERT INTO Foo VALUES (1, 'before'), (2, 'stay');
        UPDATE Foo SET name = 'after' WHERE id = 1;
        ",
    )
    .await;

    let expected = json!([
        {
            "type": "SELECT",
            "rows": [
                { "id": 1, "name": "after" },
                { "id": 2, "name": "stay" },
            ],
        },
    ]);
    assert_eq!(
        run(&mut glue, "SELECT * FROM Foo ORDER BY id").await,
        expected
    );
}

#[wasm_bindgen_test]
async fn persists_across_reopen() {
    let mut glue = open("test-persistence").await;

    run(
        &mut glue,
        "
        CREATE TABLE Foo (id INTEGER, name TEXT);
        INSERT INTO Foo VALUES (1, 'persisted'), (2, 'data');
        DELETE FROM Foo WHERE id = 2;
        ",
    )
    .await;

    drop(glue);

    let mut glue = open("test-persistence").await;

    let expected = json!([
        {
            "type": "SELECT",
            "rows": [{ "id": 1, "name": "persisted" }],
        },
    ]);
    assert_eq!(
        run(&mut glue, "SELECT * FROM Foo ORDER BY id").await,
        expected
    );
}

async fn dump(glue: &mut Glue) -> String {
    JsFuture::from(glue.dump(&JsValue::UNDEFINED))
        .await
        .unwrap()
        .as_string()
        .unwrap()
}

async fn restore_error(glue: &mut Glue, sql: &str) -> String {
    JsFuture::from(glue.restore(sql))
        .await
        .unwrap_err()
        .as_string()
        .unwrap()
}

#[wasm_bindgen_test]
async fn dump_and_restore() {
    let mut source = open("test-dump-source").await;

    run(
        &mut source,
        "
        CREATE TABLE Parent (id INTEGER PRIMARY KEY, name TEXT);
        CREATE TABLE Child (id INTEGER, parent_id INTEGER, FOREIGN KEY (parent_id) REFERENCES Parent (id));
        INSERT INTO Parent VALUES (1, 'it''s'), (2, NULL);
        INSERT INTO Child VALUES (10, 1), (11, 2);
        ",
    )
    .await;

    let sql = dump(&mut source).await;

    let mut target = open("test-dump-target").await;
    JsFuture::from(target.restore(&sql)).await.unwrap();

    assert_eq!(dump(&mut target).await, sql);

    let expected = json!([
        {
            "type": "SELECT",
            "rows": [
                { "id": 10, "name": "it's" },
                { "id": 11, "name": null },
            ],
        },
    ]);
    assert_eq!(
        run(
            &mut target,
            "
            SELECT Child.id AS id, Parent.name AS name
            FROM Child
            JOIN Parent ON Parent.id = Child.parent_id
            ORDER BY id;
            ",
        )
        .await,
        expected
    );
}

#[wasm_bindgen_test]
async fn failed_restore_rolls_back() {
    let mut glue = open("test-restore-rollback").await;

    run(
        &mut glue,
        "
        CREATE TABLE Keep (id INTEGER);
        INSERT INTO Keep VALUES (1);
        ",
    )
    .await;
    let before = dump(&mut glue).await;

    let error = restore_error(
        &mut glue,
        "
        CREATE TABLE Added (id INTEGER PRIMARY KEY);
        INSERT INTO Added VALUES (1);
        INSERT INTO Added VALUES (1);
        ",
    )
    .await;
    assert!(error.contains("duplicate entry"), "{error}");
    assert_eq!(dump(&mut glue).await, before);

    let error = restore_error(
        &mut glue,
        "
        CREATE TABLE Added (id INTEGER);
        CREATE TABLE Keep (id INTEGER);
        ",
    )
    .await;
    assert!(error.contains("table already exists: Keep"), "{error}");
    assert_eq!(dump(&mut glue).await, before);

    for sql in ["INSERT INTO Keep VALUES (2);", "DROP TABLE Keep;"] {
        let error = restore_error(&mut glue, sql).await;
        assert!(error.contains("restore: only CREATE TABLE"), "{error}");
        assert_eq!(dump(&mut glue).await, before);
    }

    // The failed restores left no transaction open.
    run(&mut glue, "BEGIN; INSERT INTO Keep VALUES (2); COMMIT;").await;
}

#[wasm_bindgen_test]
async fn restore_leaves_an_open_transaction_alone() {
    let mut glue = open("test-restore-open-transaction").await;

    run(
        &mut glue,
        "
        CREATE TABLE Keep (id INTEGER);
        BEGIN;
        INSERT INTO Keep VALUES (1);
        ",
    )
    .await;

    let error = restore_error(&mut glue, "CREATE TABLE Added (id INTEGER);").await;
    assert!(
        error.contains("nested transaction is not supported"),
        "{error}"
    );

    // dump() reads through the open transaction and keeps it open.
    assert!(
        dump(&mut glue)
            .await
            .contains(r#"INSERT INTO "Keep" ("id") VALUES (1);"#)
    );

    run(&mut glue, "ROLLBACK;").await;

    let expected = json!([{ "type": "SELECT", "rows": [] }]);
    assert_eq!(run(&mut glue, "SELECT * FROM Keep").await, expected);
}

async fn team_execute(glue: &mut Glue, sql: &str) -> Json {
    JsFuture::from(glue.team_execute(sql))
        .await
        .unwrap()
        .into_serde()
        .unwrap()
}

async fn team_base(glue: &mut Glue) -> Option<String> {
    JsFuture::from(glue.team_base()).await.unwrap().as_string()
}

#[wasm_bindgen_test]
async fn team_write_waits_for_its_upload() {
    let mut glue = open("test-team-write").await;

    let task = r#"CREATE TABLE "Task" ("id" INT NOT NULL PRIMARY KEY);"#;
    let file = |rows: &str| format!("-- gluesql team database, format 1\n{task}\n{rows}");
    let ids = |rows: Json| json!({ "result": [{ "type": "SELECT", "rows": rows }] });

    assert_eq!(
        team_execute(
            &mut glue,
            "CREATE TABLE Task (id INTEGER PRIMARY KEY); INSERT INTO Task VALUES (1);"
        )
        .await,
        json!({
            "result": [{ "type": "CREATE TABLE" }, { "type": "INSERT", "affected": 1 }],
            "write": {
                "file": file("INSERT INTO \"Task\" (\"id\") VALUES (1);\n"),
                "base": null,
            },
        })
    );

    let error = JsFuture::from(glue.team_execute("SELECT id FROM Task"))
        .await
        .unwrap_err()
        .as_string()
        .unwrap();
    assert!(
        error.contains("a write is waiting for its upload"),
        "{error}"
    );

    JsFuture::from(glue.team_commit("v1")).await.unwrap();
    assert_eq!(team_base(&mut glue).await.as_deref(), Some("v1"));

    let shared = JsFuture::from(glue.team_dump(&JsValue::UNDEFINED))
        .await
        .unwrap()
        .as_string()
        .unwrap();
    assert_eq!(
        shared,
        format!("{task}\nINSERT INTO \"Task\" (\"id\") VALUES (1);\n")
    );
    assert!(dump(&mut glue).await.contains("__gluesql_team_meta"));

    let pending = team_execute(&mut glue, "INSERT INTO Task VALUES (2);").await;
    assert_eq!(pending["write"]["base"], json!("v1"));

    JsFuture::from(glue.team_abort()).await.unwrap();
    assert_eq!(
        team_execute(&mut glue, "SELECT id FROM Task").await,
        ids(json!([{ "id": 1 }]))
    );
    assert_eq!(team_base(&mut glue).await.as_deref(), Some("v1"));

    let latest = file("INSERT INTO \"Task\" (\"id\") VALUES (7), (8);\n");
    JsFuture::from(glue.team_load(&latest, "v2")).await.unwrap();
    assert_eq!(
        team_execute(&mut glue, "SELECT id FROM Task ORDER BY id").await,
        ids(json!([{ "id": 7 }, { "id": 8 }]))
    );
    assert_eq!(team_base(&mut glue).await.as_deref(), Some("v2"));

    let error = JsFuture::from(glue.team_load("CREATE TABLE Task (id INTEGER);", "v3"))
        .await
        .unwrap_err()
        .as_string()
        .unwrap();
    assert!(
        error.contains("the remote file is not a team database"),
        "{error}"
    );
    assert_eq!(team_base(&mut glue).await.as_deref(), Some("v2"));
}
