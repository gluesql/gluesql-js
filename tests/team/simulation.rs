use {
    crate::support::{Client, Remote, STOPPED, TempDir, Written},
    gluesql_js::team::{Execution, commit_write, execute, load},
    std::{fs, path::Path},
};

fn copy_of(dir: &TempDir, path: &Path) -> Client {
    let copy = dir.file();
    fs::copy(path, &copy).unwrap();

    Client::open("copy", &copy)
}

fn stop_at_every_write(
    dir: &TempDir,
    start: &Path,
    step: impl Fn(&mut Client) -> gluesql_js::dump::Result<()>,
) -> usize {
    let before = copy_of(dir, start).everything();

    let mut undisturbed = copy_of(dir, start);
    step(&mut undisturbed).unwrap();

    let writes = undisturbed.glue.storage.writes;
    let after = undisturbed.everything();

    assert_ne!(after, before, "the step changes nothing");

    for stop_at in 1..=writes {
        let mut client = copy_of(dir, start);
        client.glue.storage.stop_at = Some(stop_at);

        let error = step(&mut client).err().map(|error| error.to_string());
        assert_eq!(
            error.as_deref(),
            Some(format!("storage: {STOPPED}").as_str()),
            "write {stop_at} of {writes}"
        );

        client.restart();
        assert_eq!(client.everything(), before, "write {stop_at} of {writes}");

        step(&mut client).unwrap();
        assert_eq!(client.everything(), after, "write {stop_at} of {writes}");
    }

    writes
}

#[test]
fn stopping_at_any_point_of_a_step_leaves_the_database_from_before_it() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let mut a = Client::new(&dir, "a");
    let mut b = Client::new(&dir, "b");

    a.write(
        &mut remote,
        "CREATE TABLE Note (id INTEGER PRIMARY KEY, body TEXT);
         INSERT INTO Note VALUES (1, 'one'), (2, 'two');",
    );
    b.refresh(&remote).unwrap();

    let writes = stop_at_every_write(&dir, &b.path, |client| {
        let sql = "INSERT INTO Note VALUES (3, 'three');
                   UPDATE Note SET body = 'edited' WHERE id = 1;
                   DELETE FROM Note WHERE id = 2;";

        match execute(&mut client.glue, sql)? {
            Execution::Pending(_) => commit_write(&mut client.glue, "accepted"),
            Execution::Done(_) => panic!("the write changes the database"),
        }
    });
    assert!(writes > 5, "{writes}");

    a.write(
        &mut remote,
        "CREATE TABLE Tag (name TEXT PRIMARY KEY);
         INSERT INTO Tag VALUES ('new');
         DELETE FROM Note WHERE id = 1;",
    );

    let (file, version) = remote.read().unwrap();
    let writes = stop_at_every_write(&dir, &b.path, |client| {
        load(&mut client.glue, &file, &version)
    });
    assert!(writes > 5, "{writes}");

    let empty = Client::new(&dir, "c");
    let writes = stop_at_every_write(&dir, &empty.path, |client| {
        load(&mut client.glue, &file, &version)
    });
    assert!(writes > 5, "{writes}");
}

#[test]
fn a_client_that_stops_after_the_remote_accepted_its_write_finds_it_there() {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let mut a = Client::new(&dir, "a");

    a.write(
        &mut remote,
        "CREATE TABLE Counter (id INTEGER PRIMARY KEY, n INTEGER);
         INSERT INTO Counter VALUES (1, 0);",
    );

    let Execution::Pending(write) =
        execute(&mut a.glue, "UPDATE Counter SET n = n + 1 WHERE id = 1").unwrap()
    else {
        panic!("the write changes the database");
    };
    let version = remote.write(&write.file, write.base.as_deref()).unwrap();

    a.glue.storage.stop_at = Some(a.glue.storage.writes + 1);

    let error = commit_write(&mut a.glue, &version).unwrap_err().to_string();

    assert_eq!(error, format!("storage: {STOPPED}"));
    assert!(remote.read().unwrap().0.contains("(1, 1)"));

    a.restart();
    assert_eq!(a.column("SELECT n FROM Counter"), ["0"]);

    a.refresh(&remote).unwrap();
    assert_eq!(a.column("SELECT n FROM Counter"), ["1"]);
    assert_eq!(a.file(), remote.read().unwrap().0);
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;

        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

const SCHEMA: &str = "
    CREATE TABLE Log (entry TEXT PRIMARY KEY);
    CREATE TABLE Counter (id INTEGER PRIMARY KEY, n INTEGER);
    CREATE TABLE Item (id INTEGER PRIMARY KEY, body TEXT);
    INSERT INTO Counter VALUES (1, 0);
";

#[derive(Default)]
struct Tally {
    in_remote: Vec<String>,
    accepted: usize,
    conflicts: usize,
    unheard: usize,
    stops: usize,
}

fn random_schedule(seed: u64, client_count: usize, steps: usize) -> Tally {
    let dir = TempDir::new();
    let mut remote = Remote::default();
    let mut random = Random(seed);
    let mut tally = Tally::default();

    let mut clients: Vec<Client> = (0..client_count)
        .map(|index| Client::new(&dir, &format!("c{index}")))
        .collect();

    assert_eq!(clients[0].write(&mut remote, SCHEMA), Written::Accepted);
    tally.in_remote.push(SCHEMA.to_owned());

    for step in 0..steps {
        let index = random.below(client_count);
        let client = &mut clients[index];
        let name = client.name.clone();

        client.glue.storage.stop_at =
            (random.below(8) == 0).then(|| client.glue.storage.writes + 1 + random.below(10));

        if random.below(3) == 0 {
            let _ = client.refresh(&remote);
        } else {
            let id = random.below(4);
            let sql = match random.below(6) {
                0..=1 => format!("INSERT INTO Log VALUES ('{name}-{step}')"),
                2 => "UPDATE Counter SET n = n + 1 WHERE id = 1".to_owned(),
                3 => format!("INSERT INTO Item VALUES ({id}, '{name}-{step}')"),
                4 => format!("UPDATE Item SET body = '{name}-{step}' WHERE id = {id}"),
                _ => format!("DELETE FROM Item WHERE id = {id}"),
            };

            let hear_answer = random.below(6) != 0;
            let version = remote.version();
            let written = client.try_write(&mut remote, &sql, hear_answer);
            let in_remote = remote.version() != version;

            if in_remote {
                tally.in_remote.push(sql);
            }

            match written {
                Ok(Written::Accepted) => {
                    assert!(in_remote, "seed {seed}, step {step}");
                    tally.accepted += 1;
                }
                Ok(Written::Conflict) => {
                    assert!(!in_remote, "seed {seed}, step {step}");
                    assert_eq!(
                        client.file(),
                        remote.read().unwrap().0,
                        "seed {seed}, step {step}"
                    );
                    tally.conflicts += 1;
                }
                Ok(Written::Unheard) => tally.unheard += 1,
                Ok(Written::Unchanged) | Err(_) => {}
            }
        }

        client.glue.storage.stop_at = None;

        if client.stopped() {
            tally.stops += 1;
            client.restart();
        }
    }

    let (file, _) = remote.read().unwrap();

    for client in &mut clients {
        client.refresh(&remote).unwrap();
        assert_eq!(client.file(), file, "seed {seed}: {} differs", client.name);
    }

    let mut reference = Client::new(&dir, "reference");

    for sql in &tally.in_remote {
        reference.glue.execute(sql).unwrap();
    }

    assert_eq!(reference.file(), file, "seed {seed}");

    tally
}

#[test]
fn random_schedules_keep_the_remote_file_equal_to_its_writes_in_order() {
    let tallies: Vec<Tally> = std::thread::scope(|scope| {
        let running: Vec<_> = [2, 5, 10]
            .into_iter()
            .flat_map(|client_count| (1..=4).map(move |seed| (seed, client_count)))
            .map(|(seed, client_count)| {
                scope.spawn(move || {
                    random_schedule(seed * 7919 + client_count as u64, client_count, 400)
                })
            })
            .collect();

        running
            .into_iter()
            .map(|schedule| schedule.join().unwrap())
            .collect()
    });

    let total = |count: fn(&Tally) -> usize| tallies.iter().map(count).sum::<usize>();
    let in_remote = total(|tally| tally.in_remote.len());
    let accepted = total(|tally| tally.accepted);
    let conflicts = total(|tally| tally.conflicts);
    let unheard = total(|tally| tally.unheard);
    let stops = total(|tally| tally.stops);

    println!(
        "writes in the remote file {in_remote}, returned as done {accepted}, conflicts \
         {conflicts}, unheard answers {unheard}, stops {stops}"
    );

    assert!(accepted > 300, "{accepted}");
    assert!(in_remote > accepted, "{in_remote}");
    assert!(conflicts > 300, "{conflicts}");
    assert!(unheard > 50, "{unheard}");
    assert!(stops > 100, "{stops}");
}
