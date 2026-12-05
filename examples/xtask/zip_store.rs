use crate::package::{err, fs, BTreeMap, BTreeSet, Path, Res};
const LOCAL_SIG: u32 = 0x0403_4b50;
const CD_SIG: u32 = 0x0201_4b50;
const EOCD_SIG: u32 = 0x0605_4b50;
pub const UNIX_REGULAR_FILE_ATTR: u32 = 0o100644 << 16;
pub type ZipEntry = (String, u32, Vec<u8>);
macro_rules! put {
    ($b:expr => $($v:expr),+) => { $($b.extend_from_slice(&$v.to_le_bytes());)+ };
    ($b:expr; $($s:expr),+) => { $($b.extend_from_slice($s);)+ };
    ($b:expr => $($v:expr),+; $($s:expr),+) => { put!($b => $($v),+); put!($b; $($s),+); };
}
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}
fn ru(b: &[u8], o: usize, n: usize) -> Res<u32> {
    let s = opt!(b.get(o..o + n) => "Unexpected EOF in ZIP");
    Ok(s.iter().rev().fold(0u32, |a, &x| (a << 8) | x as u32))
}
pub fn write_deterministic(entries: &BTreeMap<String, Vec<u8>>) -> Res<Vec<u8>> {
    ensure!(entries.len() <= u16::MAX as usize => "Too many ZIP entries");
    let (mut out, mut cd) = (Vec::new(), Vec::new());
    for (name, data) in entries {
        let nb = name.as_bytes();
        ensure!(nb.len() <= u16::MAX as usize && data.len() <= u32::MAX as usize => "ZIP entry bounds: {name}");
        let off = ok!(u32::try_from(out.len()) => "ZIP offset overflow");
        let (crc, sz, nl) = (crc32(data), data.len() as u32, nb.len() as u16);
        let mut hdr = Vec::with_capacity(26);
        put!(hdr => 20u16, 0u16, 0u16, 0u16, 0x0021u16, crc, sz, sz, nl, 0u16);
        put!(out => LOCAL_SIG; &hdr, nb, data);
        put!(cd => CD_SIG, (3u16 << 8) | 20; &hdr);
        put!(cd => 0u16, 0u16, 0u16, UNIX_REGULAR_FILE_ATTR, off; nb);
    }
    let cd_off = ok!(u32::try_from(out.len()) => "ZIP CD offset overflow");
    let cd_sz = ok!(u32::try_from(cd.len()) => "ZIP CD size overflow");
    put!(out; &cd);
    let n = entries.len() as u16;
    put!(out => EOCD_SIG, 0u16, 0u16, n, n, cd_sz, cd_off, 0u16);
    Ok(out)
}
pub fn read_store(b: &[u8]) -> Res<Vec<ZipEntry>> {
    ensure!(b.len() >= 22 => "Archive is too small to be a ZIP file");
    let st = b.len().saturating_sub(22 + 65535);
    let eocd = opt!((st..=b.len() - 22).rev().find(|&p| ru(b, p, 4) == Ok(EOCD_SIG) && ru(b, p + 20, 2).is_ok_and(|c| p + 22 + c as usize == b.len())) => "Missing ZIP EOCD");
    let total = ru(b, eocd + 10, 2)? as usize;
    let (cd_sz, cd_off) = (ru(b, eocd + 12, 4)? as usize, ru(b, eocd + 16, 4)? as usize);
    ensure!(cd_off.checked_add(cd_sz) == Some(eocd) => "ZIP central directory bounds are invalid");
    let (mut pos, mut out, mut seen) = (cd_off, Vec::with_capacity(total), BTreeSet::new());
    for _ in 0..total {
        ensure!(pos + 46 <= eocd && ru(b, pos, 4)? == CD_SIG && ru(b, pos + 10, 2)? == 0 => "Invalid STORE ZIP central directory header");
        let (crc, comp) = (ru(b, pos + 16, 4)?, ru(b, pos + 20, 4)? as usize);
        ensure!(comp == ru(b, pos + 24, 4)? as usize => "STORE entry size mismatch");
        let nl = ru(b, pos + 28, 2)? as usize;
        let skip = ru(b, pos + 30, 2)? as usize + ru(b, pos + 32, 2)? as usize;
        let (attr, loff) = (ru(b, pos + 38, 4)?, ru(b, pos + 42, 4)? as usize);
        let nend = pos + 46 + nl;
        ensure!(nend + skip <= eocd => "Truncated ZIP central directory entry");
        let name = ok!(std::str::from_utf8(&b[pos + 46..nend]) => "Non-UTF8 ZIP entry").to_owned();
        ensure!(seen.insert(name.clone()) => "Duplicate ZIP entry: {name}");
        pos = nend + skip;
        ensure!(loff + 30 <= cd_off && ru(b, loff, 4)? == LOCAL_SIG => "Invalid local header: {name}");
        let ds = loff + 30 + ru(b, loff + 26, 2)? as usize + ru(b, loff + 28, 2)? as usize;
        let de = opt!(ds.checked_add(comp) => "ZIP entry overflow");
        ensure!(de <= cd_off => "Truncated ZIP payload for {name}");
        let data = b[ds..de].to_vec();
        ensure!(crc32(&data) == crc => "CRC-32 mismatch for ZIP entry: {name}");
        out.push((name, attr, data));
    }
    ensure!(pos == eocd => "Trailing bytes in ZIP central directory");
    Ok(out)
}
pub fn extract_store(b: &[u8], dest: &Path) -> Res<Vec<ZipEntry>> {
    let entries = read_store(b)?;
    fs::create_dir_all(dest).map_err(err)?;
    for (name, _, data) in &entries {
        ensure!(!name.starts_with('/') && !name.contains("..") && !name.contains(['\\', ':']) => "Unsafe ZIP path: {name}");
        let target = dest.join(name);
        if let Some(p) = target.parent() {
            fs::create_dir_all(p).map_err(err)?;
        }
        fs::write(&target, data).map_err(err)?;
    }
    Ok(entries)
}
