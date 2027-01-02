//! PostgreSQL, by its own programs in its container.

use super::docker::RealDocker;
use crate::{
    fault::{Done, Fault, Kind},
    machine::{Database, Databases, Docker},
    pipe::{Out, Sink},
};

/// Who owns the databases, as compose.yaml has it.
const USER: &str = "moose";
/// The one that is always there, from which the others are made and renamed.
const FIRST: &str = "postgres";
const MOST: usize = 16 << 20;

pub struct RealDatabases {
    pub docker: RealDocker,
}

/// A name goes into SQL and into arguments, so it has nothing that means more.
pub(super) fn plain(name: &str) -> Done<&str> {
    let fine = !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if fine {
        Ok(name)
    } else {
        Err(Fault::failed(
            "The name of a database has small letters, digits and _ only",
        ))
    }
}

pub(super) fn rename_sql(pairs: &[(&str, &str)]) -> Done<String> {
    let mut sql = String::new();
    for (from, _) in pairs {
        let from = plain(from)?;
        sql += &format!(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '{from}' AND pid <> pg_backend_pid();\n"
        );
    }
    sql += "BEGIN;\n";
    for (from, to) in pairs {
        sql += &format!(
            "ALTER DATABASE {} RENAME TO {};\n",
            plain(from)?,
            plain(to)?
        );
    }
    Ok(sql + "COMMIT;\n")
}

/// The server's own files are copied, which is as quick as the disk.
pub(super) fn copy_sql(from: &str, to: &str) -> Done<String> {
    let (from, to) = (plain(from)?, plain(to)?);
    Ok(format!(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '{from}' AND pid <> pg_backend_pid();\n\
         CREATE DATABASE {to} TEMPLATE {from} STRATEGY FILE_COPY;\n"
    ))
}

impl RealDatabases {
    fn container(&self) -> Done<String> {
        let parts = self.docker.parts()?.into_iter();
        let mut running = parts.filter(|part| part.service == "postgres" && part.running);
        running
            .next()
            .map(|part| part.id)
            .ok_or_else(|| Fault::new(Kind::Away, "The database doesn't run"))
    }
    fn first(&self, sql: &str) -> Done {
        self.ask(FIRST, sql).map(drop)
    }
}

impl Databases for RealDatabases {
    fn answers(&self) -> Done<bool> {
        let id = match self.container() {
            Err(fault) if fault.is(Kind::Away) && self.docker.about().is_ok() => return Ok(false),
            id => id?,
        };
        // Not by its socket, at which it answers while it is still being set up.
        match self.docker.exec(
            &id,
            &["pg_isready", "-q", "-h", "127.0.0.1", "-U", USER],
            b"",
            1_000,
        ) {
            Ok(_) => Ok(true),
            Err(fault) if matches!(fault.kind, Kind::Failed | Kind::Gone) => Ok(false),
            Err(fault) => Err(fault),
        }
    }
    fn list(&self) -> Done<Vec<Database>> {
        let sql = "SELECT datname, pg_database_size(oid), datconnlimit <> -2 FROM pg_database WHERE NOT datistemplate ORDER BY datname;";
        let rows = self.ask(FIRST, sql)?;
        let database = |row: &str| {
            let mut columns = row.split('|');
            Some(Database {
                name: columns.next()?.to_string(),
                bytes: columns.next()?.parse().ok()?,
                whole: columns.next()? == "t",
            })
        };
        let wrong = || Fault::damaged("PostgreSQL's answer isn't what it should be");
        let all = rows
            .lines()
            .map(|row| database(row).ok_or_else(wrong))
            .collect::<Done<Vec<_>>>()?;
        Ok(all
            .into_iter()
            .filter(|database| database.name != FIRST)
            .collect())
    }
    fn dump(&self, name: &str, without: &[&str], out: Sink) -> Done {
        let without = without
            .iter()
            .map(|table| Ok(format!("--exclude-table-data={}", plain(table)?)))
            .collect::<Done<Vec<_>>>()?;
        // Members' messages go first: a backup takes what the machine has left.
        let mut args = vec![
            "nice",
            "-n",
            "19",
            "pg_dump",
            "-U",
            USER,
            "-d",
            plain(name)?,
            "--format=custom",
        ];
        args.extend(without.iter().map(String::as_str));
        self.docker.exec_into(&self.container()?, &args, out)
    }
    fn read_through(&self) -> Done<Box<dyn Out>> {
        self.docker.exec_taking(
            &self.container()?,
            &["nice", "-n", "19", "pg_restore", "-f", "/dev/null"],
        )
    }
    fn create(&self, name: &str) -> Done {
        if self.list()?.iter().any(|database| database.name == name) {
            return Err(Fault::new(
                Kind::There,
                format!("The database {name} is there already"),
            ));
        }
        self.first(&format!("CREATE DATABASE {};", plain(name)?))
    }
    fn copy(&self, from: &str, to: &str) -> Done {
        self.first(&copy_sql(from, to)?)
    }
    fn load(&self, name: &str) -> Done<Box<dyn Out>> {
        let args = [
            "pg_restore",
            "-U",
            USER,
            "-d",
            plain(name)?,
            "--no-owner",
            "--exit-on-error",
        ];
        self.docker.exec_taking(&self.container()?, &args)
    }
    fn remove(&self, name: &str) -> Done {
        self.first(&format!(
            "DROP DATABASE IF EXISTS {} WITH (FORCE);",
            plain(name)?
        ))
    }
    fn rename(&self, pairs: &[(&str, &str)]) -> Done {
        self.first(&rename_sql(pairs)?)
    }
    fn ask(&self, name: &str, sql: &str) -> Done<String> {
        let args = [
            "psql",
            "-X",
            "-q",
            "-A",
            "-t",
            "-v",
            "ON_ERROR_STOP=1",
            "-U",
            USER,
            "-d",
            plain(name)?,
            "-f",
            "-",
        ];
        self.docker
            .exec(&self.container()?, &args, sql.as_bytes(), MOST)
    }
}
