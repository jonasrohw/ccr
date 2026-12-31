use std::path::Path;
use std::process::Command;
use std::{env, fs, io};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn installer(exe: &Path) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", include_str!("../install.sh"), "ccr update"])
        .arg(exe)
        .arg(VERSION);
    cmd
}

pub fn install() -> io::Result<()> {
    replace(&env::current_exe()?.canonicalize()?, None)
}

fn replace(exe: &Path, tag: Option<&str>) -> io::Result<()> {
    let binary = fs::File::open(exe)?;
    binary.try_lock()?;
    let status = installer(exe).args(tag).status()?;
    if !status.success() {
        return Err(io::Error::other(status.to_string()));
    }
    Ok(())
}

#[cfg(unix)]
pub fn on_launch() {
    use std::io::IsTerminal;
    use std::os::unix::process::CommandExt;

    // exec preserves the PID. Skip only this restart, not future invocations.
    let pid = std::process::id().to_string();
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || !io::stderr().is_terminal()
        || env::var_os("CCR_NO_AUTO_UPDATE").is_some()
        || env::var("CCR_UPDATED_PID").as_ref() == Ok(&pid)
    {
        return;
    }
    let Ok(exe) = env::current_exe().and_then(|path| path.canonicalize()) else {
        return;
    };
    if exe.with_file_name(".cargo-lock").exists() {
        return;
    }
    let Ok(result) = installer(&exe).arg("--check").output() else {
        return;
    };
    let Ok(tag) = std::str::from_utf8(&result.stdout) else {
        return;
    };
    let tag = tag.trim();
    if !result.status.success() || tag.is_empty() {
        return;
    }

    eprintln!("ccr update available  v{VERSION} → {tag}");
    loop {
        eprint!("Update now? [y/N] ");
        let mut answer = String::new();
        if io::stdin().read_line(&mut answer).is_err() {
            return;
        }
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => break,
            "" | "n" | "no" => return,
            _ => eprintln!("Please enter y or n."),
        }
    }

    eprintln!("Installing ccr {tag}…");
    if let Err(error) = replace(&exe, Some(tag)) {
        eprintln!("Update failed ({error}). Continuing with ccr {VERSION}.");
        return;
    }
    let error = Command::new(&exe)
        .args(env::args_os().skip(1))
        .env("CCR_UPDATED_PID", pid)
        .exec();
    eprintln!("Could not start {tag} ({error}). Continuing with ccr {VERSION}.");
}
