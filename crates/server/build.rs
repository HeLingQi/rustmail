use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const PLACEHOLDER_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head><meta charset="utf-8"><title>RustMail</title></head>
<body><h1>RustMail</h1><p>Frontend bundle not built yet. Run <code>cd frontend &amp;&amp; npm run build</code>.</p></body>
</html>
"#;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let src_dist = manifest_dir.join("../../frontend/dist");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let dst_dist = out_dir.join("frontend_dist");

    if dst_dist.exists() {
        let _ = fs::remove_dir_all(&dst_dist);
    }
    fs::create_dir_all(&dst_dist).expect("create OUT_DIR/frontend_dist");

    println!("cargo:rerun-if-changed={}", src_dist.display());

    if src_dist.join("index.html").is_file() {
        copy_dir_recursive(&src_dist, &dst_dist).expect("copy frontend/dist");
    } else {
        println!(
            "cargo:warning=frontend/dist/index.html missing; embedding placeholder page into rustmail binary"
        );
        fs::write(dst_dist.join("index.html"), PLACEHOLDER_HTML).expect("write placeholder html");
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        println!("cargo:rerun-if-changed={}", path.display());
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else if path.is_file() {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}
