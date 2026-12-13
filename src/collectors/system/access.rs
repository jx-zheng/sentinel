use crate::collectors::cmd::{find_binary, run_command_timeout};
use crate::collectors::SystemCollector;
use crate::model::{CollectorHealth, SessionEntry, Snapshot};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime};

pub struct AccessCollector {
    who_path: Option<String>,
    uid_map: HashMap<String, String>,
    cached_utmp_meta: Option<(u64, SystemTime)>,
    cached_sessions: Vec<SessionEntry>,
    cached_users: Vec<String>,
    cached_ssh_count: usize,
    cached_auth_meta: Option<(u64, SystemTime)>,
    cached_failed_ssh: Option<usize>,
}

impl AccessCollector {
    pub fn new() -> Self {
        Self {
            who_path: find_binary("who").map(|p| p.to_string_lossy().into_owned()),
            uid_map: load_uid_map(Path::new("/etc/passwd")),
            cached_utmp_meta: None,
            cached_sessions: Vec::new(),
            cached_users: Vec::new(),
            cached_ssh_count: 0,
            cached_auth_meta: None,
            cached_failed_ssh: None,
        }
    }
}

impl SystemCollector for AccessCollector {
    fn name(&self) -> &'static str {
        "access"
    }

    fn collect(&mut self, snap: &mut Snapshot) {
        let Some(ref who_bin) = self.who_path else {
            snap.access.health = CollectorHealth::Unavailable("who command missing".into());
            return;
        };

        let utmp_meta = ["/var/run/utmp", "/run/utmp"]
            .iter()
            .find_map(|p| fs::metadata(p).ok())
            .and_then(|m| Some((m.len(), m.modified().ok()?)));

        let utmp_unchanged = matches!(
            (self.cached_utmp_meta, utmp_meta),
            (Some(prev), Some(cur)) if prev == cur
        );

        if utmp_unchanged {
            snap.access.sessions.clone_from(&self.cached_sessions);
            snap.access.logged_in_users.clone_from(&self.cached_users);
            snap.access.ssh_session_count = self.cached_ssh_count;
            snap.access.failed_ssh_count = self.count_recent_failed_ssh("/var/log/auth.log");
            snap.access.health = CollectorHealth::Healthy;
            return;
        }

        match run_command_timeout(who_bin, &[], Duration::from_secs(2), 16 * 1024) {
            Ok(out) if out.status_code == Some(0) => {
                let sessions = parse_who_output_with_uids(&out.stdout, &self.uid_map);
                let mut users = BTreeSet::new();
                let mut ssh_count = 0usize;
                for s in &sessions {
                    users.insert(s.user.clone());
                    if s.is_ssh {
                        ssh_count += 1;
                    }
                }
                self.cached_utmp_meta = utmp_meta;
                self.cached_sessions = sessions;
                self.cached_users = users.into_iter().collect();
                self.cached_ssh_count = ssh_count;

                snap.access.sessions.clone_from(&self.cached_sessions);
                snap.access.logged_in_users.clone_from(&self.cached_users);
                snap.access.ssh_session_count = self.cached_ssh_count;
                snap.access.failed_ssh_count = self.count_recent_failed_ssh("/var/log/auth.log");
                snap.access.health = CollectorHealth::Healthy;
            }
            Ok(out) => {
                snap.access.health =
                    CollectorHealth::Unavailable(format!("who exited {:?}", out.status_code));
            }
            Err(e) => {
                snap.access.health = CollectorHealth::Unavailable(e);
            }
        }
    }
}

pub fn load_uid_map(passwd_path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(content) = fs::read_to_string(passwd_path) else {
        return map;
    };
    for line in content.lines() {
        let mut fields = line.split(':');
        let Some(user) = fields.next() else {
            continue;
        };
        let _pw = fields.next();
        let Some(uid) = fields.next() else {
            continue;
        };
        if !user.is_empty() && !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()) {
            map.insert(uid.to_string(), user.to_string());
        }
    }
    map
}

#[allow(dead_code)]
pub fn parse_who_output(stdout: &str) -> Vec<SessionEntry> {
    parse_who_output_with_uids(stdout, &HashMap::new())
}

pub fn parse_who_output_with_uids(
    stdout: &str,
    uid_map: &HashMap<String, String>,
) -> Vec<SessionEntry> {
    let mut sessions = Vec::new();
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let raw_user = parts[0];
        let user = if raw_user.bytes().all(|b| b.is_ascii_digit()) {
            uid_map
                .get(raw_user)
                .cloned()
                .unwrap_or_else(|| raw_user.to_string())
        } else {
            raw_user.to_string()
        };
        let tty = parts[1].to_string();
        let login_time = format!("{} {}", parts[2], parts[3]);
        let source = parts
            .get(4)
            .map(|s| s.trim_matches(|c| c == '(' || c == ')').to_string())
            .filter(|s| !s.is_empty());

        let is_ssh = tty.starts_with("pts/")
            && source
                .as_deref()
                .map(|s| !s.starts_with("tmux") && !s.starts_with(':'))
                .unwrap_or(false);

        sessions.push(SessionEntry {
            user,
            tty,
            source,
            login_time,
            is_ssh,
        });
    }
    sessions.truncate(16);
    sessions
}

impl AccessCollector {
    fn count_recent_failed_ssh(&mut self, path: &str) -> Option<usize> {
        let meta = fs::metadata(path).ok()?;
        let len = meta.len();
        let modified = meta.modified().ok()?;
        if let Some((prev_len, prev_mod)) = self.cached_auth_meta {
            if prev_len == len && prev_mod == modified {
                return self.cached_failed_ssh;
            }
        }
        let mut f = File::open(path).ok()?;
        let tail_bytes = 64 * 1024;
        if len > tail_bytes {
            let _ = f.seek(SeekFrom::End(-(tail_bytes as i64)));
        }
        let mut buf = String::new();
        f.read_to_string(&mut buf).ok()?;
        let count = buf
            .lines()
            .filter(|l| {
                l.contains("sshd")
                    && (l.contains("Failed password")
                        || l.contains("Invalid user")
                        || l.contains("Connection closed by authenticating user"))
            })
            .count();
        self.cached_auth_meta = Some((len, modified));
        self.cached_failed_ssh = Some(count);
        Some(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_who_sessions_and_distinguishes_tmux() {
        let sample = "\
alice  pts/0        2026-01-15 09:00 (100.64.0.10)
alice  pts/1        2026-01-15 09:05 (tmux(4295).%0)
";
        let sessions = parse_who_output(sample);
        assert_eq!(sessions.len(), 2);
        assert!(sessions[0].is_ssh);
        assert_eq!(sessions[0].source.as_deref(), Some("100.64.0.10"));
        assert!(!sessions[1].is_ssh);
    }

    #[test]
    fn resolves_numeric_uid_to_username_with_fallback() {
        let mut uid_map = HashMap::new();
        uid_map.insert("1000".to_string(), "jxzheng".to_string());

        let sample = "\
1000   pts/1        2026-12-12 22:56 (100.64.66.21)
1001   pts/2        2026-12-12 22:57 (100.64.66.22)
";
        let sessions = parse_who_output_with_uids(sample, &uid_map);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].user, "jxzheng");
        assert_eq!(sessions[1].user, "1001");
    }
}
