//! 1. 免安裝 MinGW 的 GNU 工具鏈沒有附 shlwapi 的匯入庫，轉用 winapi 套件裡的同一份。
//! 2. 工具鏈也沒有資源編譯器（windres），所以直接寫出含圖示的 COFF 物件檔交給連結器。
//! 產物放在 OUT_DIR 而不是專案裡，因為 ld 讀不了含中文的路徑。

#[allow(dead_code)]
#[path = "src/color.rs"]
mod color;
#[path = "src/icon.rs"]
mod icon;

const SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];

fn main() {
    for f in ["build.rs", "src/icon.rs", "src/color.rs"] {
        println!("cargo:rerun-if-changed={f}");
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let out = std::env::var("OUT_DIR").unwrap();
        std::fs::write(format!("{out}/libshlwapi.a"), "INPUT(-lwinapi_shlwapi)\n").unwrap();
        println!("cargo:rustc-link-search=native={out}");
        let obj = format!("{out}/icon.o");
        std::fs::write(&obj, coff(&resources())).unwrap();
        println!("cargo:rustc-link-arg-bin=halo={obj}");
    }
}

fn u16s(b: &mut Vec<u8>, v: &[u16]) {
    v.iter().for_each(|x| b.extend(x.to_le_bytes()));
}

fn u32s(b: &mut Vec<u8>, v: &[u32]) {
    v.iter().for_each(|x| b.extend(x.to_le_bytes()));
}

/// 圖示用的 32 位元 DIB：由下往上的 BGRA，後面接 1 位元遮罩。
fn dib(n: u32, rgba: &[u8]) -> Vec<u8> {
    let mut b = vec![];
    u32s(&mut b, &[40, n, n * 2]);
    u16s(&mut b, &[1, 32]);
    u32s(&mut b, &[0; 6]);
    let rows = || rgba.chunks_exact(n as usize * 4).rev();
    for row in rows() {
        row.chunks_exact(4).for_each(|p| b.extend([p[2], p[1], p[0], p[3]]));
    }
    for row in rows() {
        let mut m = vec![0u8; (n as usize).div_ceil(32) * 4];
        for (x, p) in row.chunks_exact(4).enumerate() {
            if p[3] == 0 {
                m[x / 8] |= 0x80 >> (x % 8);
            }
        }
        b.extend(m);
    }
    b
}

/// （類型, 編號, 內容）。3 是 RT_ICON，14 是 RT_GROUP_ICON。
fn resources() -> Vec<(u32, u32, Vec<u8>)> {
    let mut group = vec![];
    u16s(&mut group, &[0, 1, SIZES.len() as u16]);
    let mut all = vec![];
    for (i, n) in SIZES.into_iter().enumerate() {
        let data = dib(n, &icon::ring(n));
        group.extend([n as u8, n as u8, 0, 0]); // 256 依規定寫成 0
        u16s(&mut group, &[1, 32]);
        u32s(&mut group, &[data.len() as u32]);
        u16s(&mut group, &[i as u16 + 1]);
        all.push((3, i as u32 + 1, data));
    }
    all.push((14, 1, group));
    all
}

/// 只有一個 .rsrc 區段的 x64 COFF：類型 → 編號 → 語言三層目錄，再接資料。
fn coff(res: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
    const SUB: u32 = 0x8000_0000;
    let mut types: Vec<u32> = res.iter().map(|r| r.0).collect();
    types.dedup();
    let dir = |b: &mut Vec<u8>, n: usize| {
        u32s(b, &[0, 0, 0]);
        u16s(b, &[0, n as u16]);
    };
    let ids = 16 + 8 * types.len() as u32; // 第二層起點
    let langs = ids + 16 * types.len() as u32 + 8 * res.len() as u32;
    let entries = langs + 24 * res.len() as u32;
    let mut data_at = entries + 16 * res.len() as u32;

    let mut s = vec![];
    dir(&mut s, types.len());
    let mut at = ids;
    for t in &types {
        u32s(&mut s, &[*t, SUB | at]);
        at += 16 + 8 * res.iter().filter(|r| r.0 == *t).count() as u32;
    }
    for t in &types {
        dir(&mut s, res.iter().filter(|r| r.0 == *t).count());
        for (i, r) in res.iter().enumerate().filter(|(_, r)| r.0 == *t) {
            u32s(&mut s, &[r.1, SUB | (langs + 24 * i as u32)]);
        }
    }
    for i in 0..res.len() as u32 {
        dir(&mut s, 1);
        u32s(&mut s, &[0x409, entries + 16 * i]);
    }
    let mut relocs = vec![];
    for r in res {
        relocs.push(s.len() as u32);
        u32s(&mut s, &[data_at, r.2.len() as u32, 0, 0]);
        data_at += (r.2.len() as u32).next_multiple_of(8);
    }
    for r in res {
        s.extend(&r.2);
        s.resize(s.len().next_multiple_of(8), 0);
    }

    let (raw, size) = (60, s.len() as u32);
    let mut o = vec![];
    u16s(&mut o, &[0x8664, 1]);
    u32s(&mut o, &[0, raw + size + 10 * relocs.len() as u32, 1]);
    u16s(&mut o, &[0, 0]);
    o.extend(b".rsrc\0\0\0");
    u32s(&mut o, &[0, 0, size, raw, raw + size, 0]);
    u16s(&mut o, &[relocs.len() as u16, 0]);
    u32s(&mut o, &[0x4030_0040]); // 已初始化資料、可讀、4 位元組對齊
    o.extend(s);
    for at in relocs {
        u32s(&mut o, &[at, 0]);
        u16s(&mut o, &[3]); // IMAGE_REL_AMD64_ADDR32NB
    }
    o.extend(b".rsrc\0\0\0");
    u32s(&mut o, &[0]);
    u16s(&mut o, &[1, 0]);
    o.extend([3, 0]);
    u32s(&mut o, &[4]); // 空的字串表
    o
}
