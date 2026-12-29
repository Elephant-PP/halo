//! CSP 有沒有在等連接。看系統的連接表就知道，不必一直去敲門；
//! 也順便確認對方真的是 CSP，才把配對密碼送過去。

use super::{protocol::Pairing, qr};
use crate::win::{exe_name, Window};
use std::{collections::BTreeSet, ptr};
use windows_sys::Win32::{Foundation::ERROR_INSUFFICIENT_BUFFER, NetworkManagement::IpHelper::*};

/// 端到端測試時，在編譯期換成測試用的程式，才不會碰到真的 CSP。
pub const CSP: &str = match option_env!("HALO_CSP_EXE") {
    Some(exe) => exe,
    None => "clipstudiopaint.exe",
};

#[derive(Clone, Debug, PartialEq)]
pub enum Door {
    /// CSP 沒有開
    Absent,
    /// 還在啟動，或忙到沒空回應
    Waking,
    /// 開著，但沒有在等連接
    Shut,
    /// 已經連著別的程式
    Taken(String),
    /// 正在等連接
    Open { pid: u32, port: u16 },
}

/// 怎麼找到 CSP；測試時換成假的。
pub trait Finder: Send {
    /// `port` 是上次連接用的埠。
    fn door(&mut self, port: Option<u16>) -> Door;
    /// 自動找二維碼：只看 CSP 自己的視窗。
    fn peek(&mut self) -> Option<Pairing>;
    /// 使用者按了「連接」：整個螢幕都找。
    fn scan(&mut self) -> Option<Pairing>;
}

#[derive(Default)]
pub struct Local {
    peek: qr::Peek,
}

impl Finder for Local {
    fn door(&mut self, port: Option<u16>) -> Door {
        let pids: BTreeSet<u32> = Window::all().into_iter().map(Window::pid).collect();
        let csp: Vec<u32> = pids.into_iter().filter(|p| exe_name(*p) == CSP).collect();
        let door = match rows() {
            Some(rows) => judge(&rows, &csp, port),
            // 讀不到連接表就直接去連連看
            None => match (csp.first(), port) {
                (Some(pid), Some(port)) => Door::Open { pid: *pid, port },
                (Some(_), None) => Door::Shut,
                (None, _) => Door::Absent,
            },
        };
        let ready = |pid| Window::largest(|w| w.pid() == pid && w.is_main_frame()).is_some_and(Window::responding);
        match door {
            Door::Open { pid, .. } if !ready(pid) => Door::Waking,
            d => d,
        }
    }

    fn peek(&mut self) -> Option<Pairing> {
        self.peek.look()
    }

    fn scan(&mut self) -> Option<Pairing> {
        qr::scan()
    }
}

const LISTEN: u32 = MIB_TCP_STATE_LISTEN as u32;
const ESTABLISHED: u32 = MIB_TCP_STATE_ESTAB as u32;

#[derive(Clone, Copy, Debug)]
struct Row {
    state: u32,
    local: u16,
    remote: u16,
    pid: u32,
}

fn judge(rows: &[Row], csp: &[u32], port: Option<u16>) -> Door {
    if csp.is_empty() {
        return Door::Absent;
    }
    let of_csp = |state: u32| rows.iter().filter(move |r| r.state == state && csp.contains(&r.pid));
    let open = of_csp(LISTEN).find(|r| Some(r.local) == port).or_else(|| of_csp(LISTEN).next());
    if let Some(r) = open {
        return Door::Open { pid: r.pid, port: r.local };
    }
    let taken = of_csp(ESTABLISHED).find(|r| Some(r.local) == port)
        .and_then(|r| rows.iter().find(|o| (o.local, o.remote) == (r.remote, r.local) && o.pid != r.pid));
    taken.map_or(Door::Shut, |o| Door::Taken(exe_name(o.pid)))
}

/// 本機所有 TCP 連接，IPv4 與 IPv6 都看。
fn rows() -> Option<Vec<Row>> {
    let mut v = table(2, 6, |r| Row { state: r[0], local: port(r[2]), remote: port(r[4]), pid: r[5] })?;
    v.extend(table(23, 14, |r| Row { state: r[12], local: port(r[5]), remote: port(r[11]), pid: r[13] }).unwrap_or_default());
    Some(v)
}

fn port(v: u32) -> u16 {
    u16::from_be(v as u16)
}

fn table(family: u32, width: usize, row: impl Fn(&[u32]) -> Row) -> Option<Vec<Row>> {
    let mut size = 0u32;
    let ask = |buf: *mut u32, size: &mut u32| unsafe {
        GetExtendedTcpTable(buf as _, size, 0, family, TCP_TABLE_OWNER_PID_ALL, 0)
    };
    ask(ptr::null_mut(), &mut size);
    for _ in 0..4 {
        size += 4096; // 兩次呼叫之間連接可能變多
        let mut buf = vec![0u32; size as usize / 4];
        match ask(buf.as_mut_ptr(), &mut size) {
            0 => return Some(buf[1..].chunks_exact(width).take(buf[0] as usize).map(row).collect()),
            ERROR_INSUFFICIENT_BUFFER => {}
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    /// 用真的連接表確認欄位沒有讀錯。
    #[test]
    fn the_real_table_shows_who_listens_and_who_is_connected() {
        let me = std::process::id();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let find = |state: u32| rows().unwrap().into_iter().find(|r| r.state == state && r.local == port && r.pid == me);
        assert!(find(LISTEN).is_some());
        assert_eq!(judge(&rows().unwrap(), &[me], Some(port)), Door::Open { pid: me, port });
        let c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (_s, _) = l.accept().unwrap();
        assert_eq!(find(ESTABLISHED).unwrap().remote, c.local_addr().unwrap().port());

        let six = TcpListener::bind("[::1]:0").unwrap();
        let port = six.local_addr().unwrap().port();
        assert!(rows().unwrap().iter().any(|r| r.state == LISTEN && r.local == port && r.pid == me));
    }

    #[test]
    fn what_the_table_means() {
        let row = |state, local, remote, pid| Row { state, local, remote, pid };
        let (csp, me) = (10, std::process::id());
        let other = row(LISTEN, 80, 0, 4);
        assert_eq!(judge(&[other], &[], Some(32035)), Door::Absent);
        assert_eq!(judge(&[other], &[csp], Some(32035)), Door::Shut);
        // 換了埠也找得到；兩個都在等就用上次那個
        assert_eq!(judge(&[other, row(LISTEN, 5000, 0, csp)], &[csp], Some(32035)), Door::Open { pid: csp, port: 5000 });
        let both = [row(LISTEN, 5000, 0, csp), row(LISTEN, 32035, 0, csp)];
        assert_eq!(judge(&both, &[csp], Some(32035)), Door::Open { pid: csp, port: 32035 });
        assert_eq!(judge(&both, &[csp], None), Door::Open { pid: csp, port: 5000 });
        // 同一個埠被別的程式占用時，不能把密碼送過去
        assert_eq!(judge(&[row(LISTEN, 32035, 0, 77)], &[csp], Some(32035)), Door::Shut);
        // 正連著別人：說得出是誰
        let taken = [row(ESTABLISHED, 32035, 50001, csp), row(ESTABLISHED, 50001, 32035, me)];
        assert_eq!(judge(&taken, &[csp], Some(32035)), Door::Taken(exe_name(me)));
        // CSP 自己上網的連接不算
        assert_eq!(judge(&[row(ESTABLISHED, 51000, 443, csp)], &[csp], Some(32035)), Door::Shut);
    }
}
