//! Approval of a command by touching a security key. `ssh-keygen` signs a
//! fresh challenge, and only a valid signature made with a touch approves.

use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    flag,
};
use ssh_key::{Algorithm, PublicKey, SshSig};

use crate::{ancestry::Prompt, config, helper};

const NAMESPACE: &str = "yk-nudge-approve";
/// Set for the helper of an approval: the command and folder to show.
const COMMAND_ENV: &str = "YK_NUDGE_APPROVE_COMMAND";
const FOLDER_ENV: &str = "YK_NUDGE_APPROVE_FOLDER";
/// The notice must show the whole command, so longer ones are refused.
const MAX_COMMAND_CHARS: usize = 400;
/// Set in the signature's flags when the key was touched.
const USER_PRESENT: u8 = 0x01;
/// flags (u8) and counter (u32) at the end of a security key signature.
const TRAILER_LEN: usize = 5;

/// Runs `approve COMMAND`, or the helper that an approval starts, if this
/// program was started for that. Both the command and the settings app call
/// this first.
pub fn dispatch() -> Option<ExitCode> {
    let args: Vec<String> = env::args().skip(1).collect();
    // Told apart by the arguments too, so the variable alone cannot turn off
    // `approve`.
    if args.iter().all(|a| a.starts_with("-v")) && prompt().is_some() {
        return Some(helper::run());
    }
    let [name, command @ ..] = &args[..] else {
        return None;
    };
    if name != "approve" || command.is_empty() {
        return None;
    }
    Some(match approve(&command.join(" ")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yk-nudge: not approved: {e}");
            ExitCode::FAILURE
        }
    })
}

/// Returns once the user approved `command` with a touch.
pub fn approve(command: &str) -> io::Result<()> {
    if command.trim().is_empty() {
        return Err(io::Error::other("there is no command to approve"));
    }
    let shown = printable(command);
    if shown.chars().count() > MAX_COMMAND_CHARS {
        return Err(io::Error::other(format!(
            "the command is too long to show (over {MAX_COMMAND_CHARS} characters)"
        )));
    }
    let key_path = config::Config::load()?.approval_key.ok_or_else(|| {
        io::Error::other(format!(
            "set `approval_key` to a security key's .pub file in {}",
            config::path().map_or("config.toml".into(), |p| p.display().to_string())
        ))
    })?;
    let key_path = config::expand(&key_path);
    let key = read_key(&key_path)?;
    let folder = env::current_dir()?.display().to_string();

    let mut challenge = vec![0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut challenge)?;
    let signature = sign(&key_path, &challenge, &shown, &printable(&folder))?;
    verify(&key, &challenge, &signature)
}

/// The notice for the approval this helper belongs to, if any.
pub fn prompt() -> Option<Prompt> {
    Some(Prompt {
        headline: env::var(COMMAND_ENV).ok()?,
        detail: env::var(FOLDER_ENV).ok().map(|f| format!("in {f}")),
    })
}

/// Public key files of security keys in `~/.ssh`.
pub fn local_keys() -> Vec<String> {
    let mut keys: Vec<String> = config::expand("~/.ssh")
        .read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p.extension().is_some_and(|e| e == "pub") && read_key(p).is_ok())
        .filter_map(|p| config::folder_name(p.to_str()?).ok())
        .collect();
    keys.sort();
    keys
}

pub(crate) fn read_key(path: &Path) -> io::Result<PublicKey> {
    let error = |e: String| io::Error::other(format!("{}: {e}", path.display()));
    let text = fs::read_to_string(path).map_err(|e| error(e.to_string()))?;
    let key = PublicKey::from_openssh(&text).map_err(|e| error(e.to_string()))?;
    match key.algorithm() {
        Algorithm::SkEd25519 | Algorithm::SkEcdsaSha2NistP256 => Ok(key),
        _ => Err(error("not a security key (sk-) public key".into())),
    }
}

/// The `ssh-keygen` on PATH, except that the one in macOS cannot use security
/// keys. Apps started from the Dock do not have Homebrew on their PATH.
fn ssh_keygen() -> PathBuf {
    let on_path = env::var_os("PATH").and_then(|path| {
        env::split_paths(&path)
            .map(|dir| dir.join("ssh-keygen"))
            .find(|p| p.is_file())
    });
    let homebrew = ["/opt/homebrew", "/usr/local"]
        .iter()
        .map(|prefix| Path::new(prefix).join("opt/openssh/bin/ssh-keygen"))
        .find(|p| p.is_file());
    on_path
        .filter(|p| cfg!(not(target_os = "macos")) || p != Path::new("/usr/bin/ssh-keygen"))
        .or(homebrew)
        .unwrap_or_else(|| "ssh-keygen".into())
}

fn sign(key: &Path, challenge: &[u8], command: &str, folder: &str) -> io::Result<String> {
    // Registered before the spawn, so a signal never leaves the key waiting.
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        flag::register(signal, Arc::clone(&stop))?;
    }
    let mut child = Command::new(ssh_keygen())
        .args(["-q", "-Y", "sign", "-n", NAMESPACE, "-f"])
        .arg(key)
        // This program again, as the helper that shows the notice.
        .env("SSH_SK_HELPER", env::current_exe()?)
        .env(COMMAND_ENV, command)
        .env(FOLDER_ENV, folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| io::Error::other(format!("cannot run ssh-keygen: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        // If ssh-keygen ended early, its exit status tells.
        let _ = stdin.write_all(challenge);
    }
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if stop.load(Ordering::Relaxed) {
            // The helper stops when ssh-keygen is gone.
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("interrupted"));
        }
        thread::sleep(Duration::from_millis(20));
    };
    if !status.success() {
        return Err(io::Error::other("the key did not sign"));
    }
    let mut signature = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        stdout.read_to_string(&mut signature)?;
    }
    Ok(signature)
}

fn verify(key: &PublicKey, challenge: &[u8], signature: &str) -> io::Result<()> {
    let invalid = |e| io::Error::other(format!("invalid signature: {e}"));
    let signature = SshSig::from_pem(signature).map_err(invalid)?;
    key.verify(NAMESPACE, challenge, &signature)
        .map_err(invalid)?;
    // Keys made with `no-touch-required` sign without a touch.
    let bytes = signature.signature().as_bytes();
    let flags = bytes.len().checked_sub(TRAILER_LEN).map(|i| bytes[i]);
    if flags.is_some_and(|f| f & USER_PRESENT != 0) {
        Ok(())
    } else {
        Err(io::Error::other("the key signed without a touch"))
    }
}

/// `text` on one line, with characters that could disguise it made visible.
fn printable(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\n' => out.push_str(" ⏎ "),
            '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}' => out.extend(c.escape_unicode()),
            c if c.is_control() => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};
    use ssh_key::{
        HashAlg, LineEnding, Signature,
        public::{Ed25519PublicKey, KeyData, SkEd25519},
    };

    use super::*;

    /// What a security key returns for `message`, and its public key.
    fn sk_sign(seed: u8, namespace: &str, message: &[u8], flags: u8) -> (PublicKey, String) {
        let secret = SigningKey::from_bytes(&[seed; 32]);
        let public = Ed25519PublicKey(secret.verifying_key().to_bytes());
        let public = KeyData::SkEd25519(SkEd25519::new(public, "ssh:"));
        let trailer = [flags, 0, 0, 0, 1];
        let mut signed = Sha256::digest("ssh:").to_vec();
        signed.extend(trailer);
        signed.extend(Sha256::digest(
            SshSig::signed_data(namespace, HashAlg::Sha512, message).unwrap(),
        ));
        let mut data = secret.sign(&signed).to_bytes().to_vec();
        data.extend(trailer);
        let signature = Signature::new(Algorithm::SkEd25519, data).unwrap();
        let signature = SshSig::new(public.clone(), namespace, HashAlg::Sha512, signature).unwrap();
        (public.into(), signature.to_pem(LineEnding::LF).unwrap())
    }

    #[test]
    fn only_a_touch_for_this_challenge_approves() {
        let (key, touched) = sk_sign(1, NAMESPACE, b"challenge", USER_PRESENT);
        verify(&key, b"challenge", &touched).unwrap();

        assert!(verify(&key, b"another", &touched).is_err());
        let (_, untouched) = sk_sign(1, NAMESPACE, b"challenge", 0);
        let e = verify(&key, b"challenge", &untouched).unwrap_err();
        assert!(e.to_string().contains("without a touch"));
        let (_, other_key) = sk_sign(2, NAMESPACE, b"challenge", USER_PRESENT);
        assert!(verify(&key, b"challenge", &other_key).is_err());
        let (_, git) = sk_sign(1, "git", b"challenge", USER_PRESENT);
        assert!(verify(&key, b"challenge", &git).is_err());
        assert!(verify(&key, b"challenge", "").is_err());
    }

    #[test]
    fn disguised_commands_are_visible() {
        assert_eq!(printable("git push\nrm x"), "git push ⏎ rm x");
        assert_eq!(printable("a\u{202e}b\rc"), "a\\u{202e}b\\rc");
        assert_eq!(printable("git commit -m '한글'"), "git commit -m '한글'");
    }
}
