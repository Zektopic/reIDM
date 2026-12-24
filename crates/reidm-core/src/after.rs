//! A program of the user's that is started for each finished download, with the file as an argument: a
//! virus scanner, a script that sorts, a player.
//!
//! Whoever chooses it chooses a program that runs as the user, so it is a setting of the window and of
//! whoever holds the API's token, and of nothing else: not of remote control, a browser's extension,
//! aria2's `changeGlobalOption` or a restored backup. No shell is involved. The program is named by its
//! full path, never looked for, and the file's name, which a web site chooses, is one argument that
//! begins with a folder: it can't be taken for an option, or for a second command.

use crate::{Extracting, Manager, Status};
use anyhow::{bail, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};

/// What stands for the file in an argument.
const FILE: &str = "{file}";
/// How long one may take. A scan of a big archive takes minutes; a program that waits for somebody
/// would otherwise keep the computer awake for ever.
const LONGEST: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 600 });
/// How many run at once: a batch of a thousand small files must not start a thousand scanners.
pub(crate) const AT_ONCE: usize = 2;
/// How much of what one says goes into the log: its last words.
const KEPT: usize = 4 << 10;

/// Whether `program` can be started for downloads; an empty one is none.
pub(crate) fn check(program: &Path, args: &[String]) -> Result<()> {
    if args.len() > 50 || args.iter().any(|a| a.len() > 4096 || a.contains('\0')) {
        bail!("a program takes at most 50 arguments of 4096 letters here");
    }
    if program.as_os_str().is_empty() {
        return Ok(());
    }
    if !program.is_absolute() {
        bail!("the program needs its full path, not {}: nothing is looked for by its name", program.display());
    }
    // Windows gives these to its command interpreter, which reads more into a file's name than a name.
    if program.extension().is_some_and(|e| ["bat", "cmd"].iter().any(|b| e.eq_ignore_ascii_case(b))) {
        bail!("a .bat or .cmd file would be run by a shell, which a file's name could give orders to: use a program, such as powershell.exe with -File and your script among its arguments");
    }
    let m = std::fs::metadata(program).ok().filter(|m| m.is_file());
    let Some(_m) = m else { bail!("there is no program {}", program.display()) };
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&_m.permissions()) & 0o111 == 0 {
        bail!("{} is not a program: it may not be executed (chmod +x)", program.display());
    }
    Ok(())
}

/// Whether both are one file, by whatever names: another spelling where case doesn't count, or a link.
fn one_file(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a, b)| a == b)
}

/// The files that are run after each download: the program, and a script among its arguments, `sort.py` or
/// `--script=/x/sort.py`.
fn runs(program: &Path, args: &[String]) -> Vec<PathBuf> {
    const SCRIPTS: &[&str] = &["py", "pyw", "pyz", "js", "mjs", "cjs", "ts", "rb", "pl", "php", "lua", "tcl", "sh", "bash", "zsh", "fish", "ps1", "psm1", "vbs", "wsf", "jar", "exe"];
    let script = |p: &Path| p.extension().is_some_and(|e| SCRIPTS.iter().any(|s| e.eq_ignore_ascii_case(s))) && p.is_file();
    let named = args.iter().flat_map(|a| [Some(a.as_str()), a.split_once('=').map(|(_, v)| v)]).flatten().map(|a| PathBuf::from(a.trim_matches('"')));
    std::iter::once(program.to_path_buf()).chain(named.filter(|p| p.is_absolute() && script(p))).collect()
}

/// What of it lies in one of the `folders` that downloads are saved to, `file` itself apart. A web site chooses what else is there:
/// Windows loads libraries from beside a program, and Python takes `zipfile.py` from beside a script.
fn among_downloads(program: &Path, args: &[String], file: &Path, folders: &[PathBuf]) -> Option<PathBuf> {
    runs(program, args).into_iter().find(|p| p.parent().is_some_and(|d| folders.iter().any(|f| one_file(d, f))) && !one_file(p, file))
}

/// The arguments for `file`: in the place of `{file}`, or last where that isn't among them.
fn arguments(args: &[String], file: &Path) -> Vec<OsString> {
    let mut out: Vec<OsString> = args
        .iter()
        .map(|a| {
            let mut arg = OsString::new();
            for (i, part) in a.split(FILE).enumerate() {
                if i > 0 {
                    arg.push(file);
                }
                arg.push(part);
            }
            arg
        })
        .collect();
    if !args.iter().any(|a| a.contains(FILE)) {
        out.push(file.into());
    }
    out
}

/// The end of what `from` says, however much that is.
async fn last_words(from: Option<impl AsyncRead + Unpin>) -> Vec<u8> {
    let (mut kept, mut buf) = (Vec::new(), [0u8; 4096]);
    let Some(mut from) = from else { return kept };
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        kept.extend_from_slice(&buf[..n]);
        let over = kept.len().saturating_sub(KEPT);
        kept.drain(..over);
    }
    kept
}

/// Start `program`, wait for it, and say what went wrong, if anything did.
async fn run(id: u64, program: &Path, args: Vec<OsString>) -> Result<(), String> {
    let name = program.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    // Not the download folder: Windows looks for a program's libraries where it is started.
    if let Some(d) = program.parent() {
        cmd.current_dir(d);
    }
    // What was meant for reIDM alone.
    for (k, _) in std::env::vars_os().filter(|(k, _)| k.to_string_lossy().starts_with("REIDM_")) {
        cmd.env_remove(k);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn().map_err(|e| format!("{name} could not be started: {e}"))?;
    let said = async { tokio::join!(last_words(child.stdout.take()), last_words(child.stderr.take())) };
    let (out, err) = match tokio::time::timeout(LONGEST, said).await {
        Ok(s) => s,
        Err(_) => {
            let _ = child.kill().await;
            return Err(format!("{name} was stopped: it had not finished after {} minutes", LONGEST.as_secs() / 60));
        }
    };
    let status = match tokio::time::timeout(LONGEST, child.wait()).await {
        Ok(s) => s.map_err(|e| format!("{name}: {e}"))?,
        Err(_) => return Err(format!("{name} does not end")),
    };
    let clean = |b: &[u8]| String::from_utf8_lossy(b).chars().map(|c| if c.is_control() && c != '\n' { ' ' } else { c }).collect::<String>().trim().to_string();
    tracing::info!("download {id}: {name} ended with {status}. {}\n{}", clean(&out), clean(&err));
    match status.code() {
        Some(0) => Ok(()),
        Some(n) => Err(format!("{name} reported a problem (exit code {n}); what it said is in reIDM's log")),
        None => Err(format!("{name} broke off ({status})")),
    }
}

impl Manager {
    /// The program that is run for each finished download, when there is one.
    pub(crate) fn runs_after(&self) -> Option<(PathBuf, Vec<String>)> {
        let s = self.0.settings.lock().unwrap();
        s.run_after.clone().map(|p| (p, s.run_after_args.clone()))
    }

    /// Whether `path` is run after each download, by whatever name: no download may take its place.
    pub(crate) fn is_run_after(&self, path: &Path) -> bool {
        self.runs_after().is_some_and(|(p, args)| runs(&p, &args).iter().any(|r| one_file(r, path)))
    }

    /// Run the user's program on finished download `id`. False when it reported a problem, which the
    /// download then shows. `_under_way` keeps the computer from being shut down meanwhile.
    pub(crate) async fn run_after(&self, id: u64, _under_way: &Extracting) -> bool {
        let Some((program, args)) = self.runs_after() else { return true };
        let Ok(_turn) = self.0.programs.acquire().await else { return true };
        // Removed, or started again, while it waited its turn.
        let Some(it) = self.get(id).filter(|i| i.status == Status::Done) else { return true };
        let Ok(file) = std::path::absolute(&it.path) else { return true };
        // As it is now: what was checked when it was chosen may be gone, or be another kind of file.
        let r = match check(&program, &args) {
            Ok(()) => {
                let folders: Vec<PathBuf> = {
                    let s = self.0.settings.lock().unwrap();
                    s.kinds().map(|k| s.folder_of(k)).chain([s.default_dir.clone()]).chain(file.parent().map(Path::to_path_buf)).collect()
                };
                match among_downloads(&program, &args, &file, &folders) {
                    Some(p) => Err(format!("{} was not run: it is in a folder that downloads are saved to, where a web site could put something beside it that it would run too. Move it to a folder of its own", p.display())),
                    None => run(id, &program, arguments(&args, &file)).await,
                }
            }
            Err(e) => Err(format!("{e:#}")),
        };
        if let Err(e) = &r {
            tracing::warn!("download {id}: {e}");
            if let Some(it) = self.0.db.lock().unwrap().items.get_mut(&id) {
                it.program_said = Some(e.clone());
            }
            self.save();
        }
        r.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_name_is_one_argument_whatever_is_in_it() {
        let file = Path::new("/dl/-rf $(id) \"; & .zip");
        let args = |l: &[&str]| arguments(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>(), file);
        assert_eq!(args(&["--quiet"]), [OsString::from("--quiet"), file.into()], "last when it isn't said where");
        assert_eq!(args(&["-in={file}", "x"]), [OsString::from("-in=/dl/-rf $(id) \"; & .zip"), "x".into()]);
        assert_eq!(args(&[]), [OsString::from(file)]);
    }

    #[test]
    fn only_a_program_by_its_full_path_is_taken() {
        assert!(check(Path::new(""), &[]).is_ok(), "none");
        for bad in ["clamscan", "./clamscan", "/", "/no/such/program", "/x/scan.BAT", "/x/scan.cmd"] {
            assert!(check(Path::new(bad), &[]).is_err(), "{bad}");
        }
        assert!(check(&std::env::current_exe().unwrap(), &[]).is_ok());
        assert!(check(&std::env::current_exe().unwrap(), &["a\0b".into()]).is_err());
        #[cfg(unix)]
        assert!(check(Path::new("/etc/passwd"), &[]).unwrap_err().to_string().contains("chmod"));
    }

    #[test]
    fn what_is_run_is_known_by_any_name_and_not_run_among_downloads() {
        let d = std::env::temp_dir().join(format!("reidm-beside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (dl, tools) = (d.join("dl"), d.join("tools"));
        for p in [&dl, &tools] {
            std::fs::create_dir_all(p).unwrap();
            std::fs::write(p.join("sort.py"), "").unwrap();
            std::fs::write(p.join("scan"), "").unwrap();
        }
        std::fs::write(dl.join("words.txt"), "").unwrap();
        let file = dl.join("a.zip");
        let text = |p: PathBuf| p.to_string_lossy().into_owned();
        let folders = [dl.clone()];
        let beside = |program: &Path, args: &[String], file: &Path| among_downloads(program, args, file, &folders);
        let python = tools.join("scan");
        assert_eq!(beside(&tools.join("scan"), &["--list".into(), text(dl.join("words.txt"))], &file), None, "a list is read, not run");
        assert_eq!(beside(&dl.join("scan"), &[], &file), Some(dl.join("scan")));
        for a in [text(dl.join("sort.py")), format!("--script={}", text(dl.join("sort.py"))), text(tools.join("..").join("dl").join("sort.py"))] {
            assert!(beside(&python, std::slice::from_ref(&a), &file).is_some(), "{a}");
        }
        assert_eq!(beside(&python, &[text(tools.join("sort.py"))], &file), None);
        assert_eq!(beside(&python, &["{file}".into()], &file), None);
        assert!(one_file(&tools.join("..").join("dl").join("sort.py"), &dl.join("sort.py")) && !one_file(&dl.join("sort.py"), &tools.join("sort.py")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(tools.join("scan"), d.join("link")).unwrap();
            assert!(one_file(&d.join("link"), &tools.join("scan")));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn one_that_never_ends_is_stopped() {
        let e = run(1, Path::new("/bin/sleep"), vec!["60".into()]).await.unwrap_err();
        assert!(e.contains("was stopped"), "{e}");
    }
}
