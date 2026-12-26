#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir.join("../../packaging/windows/rustmail.ico");
    let win_manifest_path = manifest_dir.join("../../packaging/windows/rustmail.manifest");

    println!("cargo:rerun-if-changed={}", ico_path.display());
    println!("cargo:rerun-if-changed={}", win_manifest_path.display());

    let ico = fs::read(&ico_path).expect("read packaging/windows/rustmail.ico");
    let win_manifest =
        fs::read(&win_manifest_path).expect("read packaging/windows/rustmail.manifest");

    let res_bytes = build_win32_res(&ico, &win_manifest);
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("rustmail.res");
    fs::write(&res_path, &res_bytes).expect("write OUT_DIR/rustmail.res");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
            let coff_path = out_dir.join("rustmail_res.o");
            compile_res_to_coff(&res_path, &coff_path);
            println!("cargo:rustc-link-arg-bins={}", coff_path.display());
        } else {
            // MSVC link.exe invokes cvtres.exe natively for .res inputs.
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
        }
    }
}

fn build_win32_res(ico: &[u8], manifest: &[u8]) -> Vec<u8> {
    assert!(ico.len() >= 6, "ico header truncated");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    assert_eq!(reserved, 0, "ico reserved must be 0");
    assert_eq!(ico_type, 1, "ico type must be 1");
    assert!(count >= 1, "ico must contain at least one image");

    let dir_end = 6 + (count as usize) * 16;
    assert!(ico.len() >= dir_end, "ico directory truncated");

    let mut out = Vec::with_capacity(ico.len() + manifest.len() + 512);
    // Required 32-byte null resource entry header marking a 32-bit .res file.
    write_res_entry(&mut out, 0, 0, 0, 0, &[]);

    let mut grp_dir = Vec::with_capacity(6 + (count as usize) * 14);
    grp_dir.extend_from_slice(&[0, 0, 1, 0]);
    grp_dir.extend_from_slice(&count.to_le_bytes());

    for i in 0..count {
        let base = 6 + (i as usize) * 16;
        let entry = &ico[base..base + 16];
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let end = offset.checked_add(size).expect("ico entry offset overflow");
        assert!(end <= ico.len(), "ico frame {i} out of bounds");

        let icon_id = i + 1;
        write_res_entry(
            &mut out,
            RT_ICON,
            icon_id,
            0x1010,
            LANG_EN_US,
            &ico[offset..end],
        );

        grp_dir.extend_from_slice(&entry[..12]);
        grp_dir.extend_from_slice(&icon_id.to_le_bytes());
    }

    write_res_entry(&mut out, RT_GROUP_ICON, 1, 0x1030, LANG_EN_US, &grp_dir);
    write_res_entry(&mut out, RT_MANIFEST, 1, 0x1030, LANG_EN_US, manifest);
    out
}

fn write_res_entry(
    out: &mut Vec<u8>,
    type_id: u16,
    name_id: u16,
    mem_flags: u16,
    lang_id: u16,
    data: &[u8],
) {
    let data_len = u32::try_from(data.len()).expect("resource entry exceeds u32");
    out.extend_from_slice(&data_len.to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&[0xFF, 0xFF]); // Type ordinal marker
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&[0xFF, 0xFF]); // Name ordinal marker
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&mem_flags.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&lang_id.to_le_bytes()); // LanguageId
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    let pad = (4 - (data.len() % 4)) % 4;
    out.resize(out.len() + pad, 0);
}

fn compile_res_to_coff(res_path: &Path, coff_path: &Path) {
    let tool = ["x86_64-w64-mingw32-windres", "windres"]
        .into_iter()
        .find(|cand| {
            Command::new(cand)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
        })
        .expect("windres not found for windows-gnu target");
    let status = Command::new(tool)
        .args(["-J", "res", "-O", "coff", "-i"])
        .arg(res_path)
        .arg("-o")
        .arg(coff_path)
        .status()
        .expect("failed to invoke windres");
    assert!(status.success(), "{tool} failed converting .res to COFF");
}
