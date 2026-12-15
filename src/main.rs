#![forbid(unsafe_code)]
//! SigmaOS-configuration-backup — config backup CLI.
//!
//! Commands:
//!   backup create PATH...         Create a .tar.gz backup of PATHs
//!   backup list                   List snapshots (newest first)
//!   backup show NAME              Show manifest for a snapshot
//!   backup restore [NAME]         Restore newest (or named) snapshot
//!   backup delete NAME            Delete a snapshot
//!
//! Root: $SIGMAOS_BACKUP_DIR else XDG data dir. Base for archive paths:
//! $SIGMAOS_BACKUP_BASE (default /). Tar: $SIGMAOS_TAR.

use std::path::PathBuf;
use std::process::ExitCode;

use configuration_backup::ConfigurationBackup;

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-configuration-backup: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-configuration-backup <command>\n\
         \n\
         commands:\n\
         \x20 create PATH...      backup files/dirs (absolute paths)\n\
         \x20 list                list snapshots\n\
         \x20 show NAME.tar.gz    show manifest\n\
         \x20 restore [NAME]      restore newest or named snapshot\n\
         \x20 delete NAME.tar.gz  delete a snapshot";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        help();
    }
    let mgr = ConfigurationBackup::new();
    match args[0].as_str() {
        "create" => {
            let paths: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();
            if paths.is_empty() {
                return fail("no paths given");
            }
            match mgr.create(&paths) {
                Ok(name) => {
                    println!("created {name}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "list" => match mgr.list() {
            Ok(snaps) => {
                for s in snaps {
                    println!("{}", s.name);
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "show" => {
            let Some(name) = args.get(1) else { usage() };
            match mgr.get(name) {
                Ok(s) => {
                    print!("{}", s.manifest);
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "restore" => match mgr.restore(args.get(1).map(String::as_str)) {
            Ok(name) => {
                println!("restored {name}");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "delete" => {
            let Some(name) = args.get(1) else { usage() };
            match mgr.delete(name) {
                Ok(()) => {
                    println!("deleted {name}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        _ => usage(),
    }
}
