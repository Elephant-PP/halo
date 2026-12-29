//! 配對資料存兩份：程式旁邊的 session.json（原版也讀得懂），
//! 以及使用者資料夾裡大家共用的一份。這樣換資料夾、換新版，或同時放著幾份 Halo，
//! 都拿得到最近一次的配對，不會互相失效。

use super::csp::Session;
use std::{fs, io, path::{Path, PathBuf}, time::SystemTime};

/// 共用的那份多記幾個：CSP 沒來得及存檔就當掉時，會退回更早的配對。
const KEEP: usize = 4;

pub struct Store {
    own: PathBuf,
    shared: Option<PathBuf>,
}

fn modified(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).ok()?.modified().ok()
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute());
        Self::at(dir.join("session.json"), local.map(|d| d.join("Halo").join("sessions.json")))
    }

    pub fn at(own: PathBuf, shared: Option<PathBuf>) -> Self {
        Self { own, shared }
    }

    fn shared(&self) -> Vec<Session> {
        let read = |p: &PathBuf| serde_json::from_slice(&fs::read(p).ok()?).ok();
        self.shared.as_ref().and_then(read).unwrap_or_default()
    }

    /// 已知的配對，最近用成功的排前面。
    pub fn all(&self) -> Vec<Session> {
        let mut v = self.shared();
        if let Some(s) = Session::load(&self.own) {
            let newest = modified(&self.own) > self.shared.as_deref().and_then(modified);
            v.insert(if newest { 0 } else { v.len() }, s);
        }
        let mut seen: Vec<String> = vec![];
        v.retain(|s| {
            let new = !seen.contains(&s.password);
            seen.push(s.password.clone());
            new
        });
        v
    }

    /// 記住剛剛用成功的配對。有一份寫得進去就算數。
    pub fn keep(&self, s: &Session) -> io::Result<()> {
        let mut v = self.all();
        v.retain(|o| o.password != s.password);
        v.insert(0, s.clone());
        v.truncate(KEEP);
        let own = if Session::load(&self.own).as_ref() == Some(s) { Ok(()) } else { s.save(&self.own) };
        let shared = self.shared.as_ref().map(|p| {
            if self.shared() == v {
                return Ok(());
            }
            p.parent().map_or(Ok(()), fs::create_dir_all)?;
            crate::config::write_atomic(p, &serde_json::to_vec(&v)?)
        });
        match shared {
            Some(Ok(())) => Ok(()),
            _ => own,
        }
    }

    /// 任何一份被改過，這個值就會不同。
    pub fn stamp(&self) -> [Option<SystemTime>; 2] {
        [modified(&self.own), self.shared.as_deref().and_then(modified)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::temp_dir;

    fn session(password: &str) -> Session {
        Session { host: "127.0.0.1".into(), port: 32035, password: password.into(), generation: "G#1:2022.12".into() }
    }

    fn passwords(s: &Store) -> Vec<String> {
        s.all().into_iter().map(|s| s.password).collect()
    }

    /// 兩份 Halo 放在不同資料夾：後來配對的那一份，另一份也用得到。
    #[test]
    fn copies_in_other_folders_share_the_latest_pairing() {
        let d = temp_dir("store");
        let shared = Some(d.join("user/Halo/sessions.json"));
        let (a, b) = (d.join("a"), d.join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let (a, b) = (Store::at(a.join("session.json"), shared.clone()), Store::at(b.join("session.json"), shared));
        assert!(a.all().is_empty());
        a.keep(&session("one")).unwrap();
        assert_eq!(passwords(&b), ["one"]);
        std::thread::sleep(std::time::Duration::from_millis(30));
        b.keep(&session("two")).unwrap();
        // a 旁邊的檔案還是舊的，但會先拿到最新的那個
        assert_eq!(Session::load(&a.own).unwrap().password, "one");
        assert_eq!(passwords(&a), ["two", "one"]);
        a.keep(&session("two")).unwrap();
        assert_eq!(Session::load(&a.own).unwrap().password, "two");
        assert_eq!(passwords(&a), ["two", "one"]);
    }

    /// 從舊版升級：旁邊只有舊版留下的 session.json，比共用的新就先用它。
    #[test]
    fn a_newer_file_from_an_old_version_wins() {
        let d = temp_dir("store-old");
        let s = Store::at(d.join("session.json"), Some(d.join("shared.json")));
        s.keep(&session("shared")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let before = s.stamp();
        session("old version").save(&s.own).unwrap();
        assert_ne!(s.stamp(), before);
        assert_eq!(passwords(&s), ["old version", "shared"]);
        for i in 0..9 {
            s.keep(&session(&format!("p{i}"))).unwrap();
        }
        assert_eq!(passwords(&s), ["p8", "p7", "p6", "p5"]);
    }

    /// 程式放在不能寫入的地方，或沒有使用者資料夾，都還能記住。
    #[test]
    fn one_writable_place_is_enough() {
        let d = temp_dir("store-ro");
        let s = Store::at(d.join("missing/session.json"), Some(d.join("x/sessions.json")));
        s.keep(&session("p")).unwrap();
        assert_eq!(passwords(&s), ["p"]);
        let s = Store::at(d.join("session.json"), None);
        s.keep(&session("q")).unwrap();
        assert_eq!(passwords(&s), ["q"]);
        assert!(Store::at(d.join("missing/session.json"), None).keep(&session("r")).is_err());
        // 壞掉的檔案當作沒有
        fs::write(d.join("x/sessions.json"), b"{oops").unwrap();
        assert!(Store::at(d.join("missing/session.json"), Some(d.join("x/sessions.json"))).all().is_empty());
    }
}
