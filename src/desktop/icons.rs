//! voicy's own icons.

use std::path::Path;

use crate::sys::files;

/// Writes the icon into `dir`, and returns its name there, which ends with a hash of the
/// icon: the desktop caches icons by name, and could show an older drawing.
pub fn write(dir: &Path, name: &str, svg: &str) -> Result<String, String> {
    let name = format!("{name}-{:08x}", fnv1a(svg));
    files::write(&dir.join(format!("{name}.svg")), svg)?;
    Ok(name)
}

/// FNV-1a, 32 bits: stable across builds, unlike std's hasher.
fn fnv1a(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::TempDir;

    #[test]
    fn the_name_changes_with_the_drawing() {
        let dir = TempDir::new();
        let name = write(&dir, "a", "<svg/>").unwrap();
        assert_ne!(name, write(&dir, "a", "<svg />").unwrap());
        let written = files::read(&dir.join(format!("{name}.svg")));
        assert_eq!(written.unwrap(), "<svg/>");
    }

    #[test]
    fn the_hash_is_fnv_1a() {
        assert_eq!(fnv1a(""), 0x811c_9dc5);
        assert_eq!(fnv1a("a"), 0xe40c_292c);
    }
}
