//! The byte layouts of Spout's shared-memory sender registry, checked against
//! the Spout2 SDK source (`SpoutSenderNames.cpp`/`.h`, commit 2bd42d2).

#![cfg_attr(not(windows), allow(dead_code))] // built elsewhere only to be tested

/// `SpoutMaxSenderNameLen`: bytes per slot in the name list.
pub const SLOT: usize = 256;
/// `sizeof(SharedTextureInfo)`.
pub const INFO_LEN: usize = 280;
/// Default of the `MaxSenders` registry value.
pub const DEFAULT_MAX: u32 = 64;
/// `DXGI_FORMAT_B8G8R8A8_UNORM`.
pub const FORMAT_BGRA8: u32 = 87;
/// Longest name we register. The SDK builds `<name>_Count_Semaphore` in a
/// 256-byte buffer, so a name near 255 would overflow it in receivers.
const NAME_MAX: usize = 200;

/// A name that is safe as part of a kernel object name.
pub fn clean_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().filter(|c| !c.is_control() && *c != '\\') {
        if out.len() + c.len_utf8() > NAME_MAX {
            break;
        }
        out.push(c);
    }
    if out.is_empty() {
        out.push_str("GRIT");
    }
    out
}

/// The `n`th candidate for a wanted name: `name`, `name_1`, `name_2`, ...
pub fn candidate(name: &str, n: u32) -> String {
    match n {
        0 => name.into(),
        n => format!("{name}_{n}"),
    }
}

/// Reads the name list: fixed slots, ended by the first empty one.
pub fn read_names(buf: &[u8]) -> Vec<Vec<u8>> {
    let mut names: Vec<Vec<u8>> = buf
        .as_chunks::<SLOT>()
        .0
        .iter()
        .map(|slot| &slot[..slot.iter().position(|&b| b == 0).unwrap_or(SLOT - 1)])
        .take_while(|name| !name.is_empty())
        .map(<[u8]>::to_vec)
        .collect();
    // the SDK holds these in a std::set
    names.sort();
    names.dedup();
    names
}

/// Writes the list back. Names beyond the capacity of `buf` are dropped.
pub fn write_names(buf: &mut [u8], names: &[Vec<u8>]) {
    let mut slots = buf.as_chunks_mut::<SLOT>().0.iter_mut();
    for name in names {
        let Some(slot) = slots.next() else { return };
        let n = name.len().min(SLOT - 1);
        slot[..n].copy_from_slice(&name[..n]);
        slot[n] = 0;
    }
    if let Some(slot) = slots.next() {
        slot[0] = 0;
    }
}

/// `SharedTextureInfo`: handle, width, height, format, usage, 256 bytes of
/// description (the sender's path), partner id.
pub fn info(handle: u32, width: u32, height: u32, path: &[u8]) -> [u8; INFO_LEN] {
    let mut out = [0; INFO_LEN];
    for (i, v) in [handle, width, height, FORMAT_BGRA8].into_iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    let n = path.len().min(255);
    out[20..20 + n].copy_from_slice(&path[..n]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_layout() {
        let i = info(0x1234, 640, 480, b"C:\\grit.exe");
        assert_eq!(i.len(), 280);
        assert_eq!(&i[0..4], &0x1234u32.to_le_bytes());
        assert_eq!(&i[4..8], &640u32.to_le_bytes());
        assert_eq!(&i[8..12], &480u32.to_le_bytes());
        assert_eq!(&i[12..16], &87u32.to_le_bytes());
        assert_eq!(&i[16..20], &[0; 4]);
        assert_eq!(&i[20..31], b"C:\\grit.exe");
        assert_eq!(&i[276..], &[0; 4]);
        assert_eq!(info(1, 1, 1, &[b'a'; 999])[275], 0);
    }

    #[test]
    fn names_round_trip_and_stay_in_bounds() {
        let mut buf = vec![0xAA; SLOT * 3];
        let names = vec![b"a".to_vec(), b"b".to_vec()];
        write_names(&mut buf, &names);
        assert_eq!(read_names(&buf), names);
        write_names(&mut buf, &names[..1]);
        assert_eq!(read_names(&buf), &names[..1]);
        write_names(&mut buf, &[]);
        assert!(read_names(&buf).is_empty());
        let many: Vec<_> = (b'a'..=b'e').map(|c| vec![c]).collect();
        write_names(&mut buf, &many);
        assert_eq!(read_names(&buf), &many[..3]);
    }

    #[test]
    fn hostile_registry_contents() {
        assert_eq!(read_names(&[1; SLOT * 2 + 7]), vec![vec![1; SLOT - 1]]);
        assert!(read_names(&[]).is_empty());
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(clean_name("a\\b\0c\n"), "abc");
        assert_eq!(clean_name(""), "GRIT");
        assert!(clean_name(&"é".repeat(500)).len() <= NAME_MAX);
        assert_eq!(candidate("x", 0), "x");
        assert_eq!(candidate("x", 2), "x_2");
    }
}
