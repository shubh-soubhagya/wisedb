//! File system ke chhote helpers.

use std::io;
use std::path::Path;

/// Directory ko disk par pakka karta hai (naya file banne / rename hone ka record).
///
/// KYON: file ka data `sync_all` se pakka hota hai, par "ye file is directory mein hai" wali entry
/// directory ka hissa hai. Bina directory sync ke power cut par nayi (ya rename hui) file ghayab ho
/// sakti hai. Windows par directory ko `File` ki tarah khol kar sync nahi kar sakte (NTFS ye khud
/// sambhalta hai), isliye wahan ye kuch nahi karta.
pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        // Khaali path ka matlab current directory.
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}
