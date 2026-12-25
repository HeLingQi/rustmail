use std::env;
use std::fs;
use std::process;

use rustmail_proto::update::{generate_ed25519_keypair_hex, sign_ed25519_hex, verify_ed25519_hex};

fn main() {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("keygen") => match generate_ed25519_keypair_hex() {
            Ok((seed, pubkey)) => {
                println!("RUSTMAIL_RELEASE_SIGNING_KEY={seed}");
                println!("RUSTMAIL_UPDATE_PUBKEY={pubkey}");
            }
            Err(e) => {
                eprintln!("keygen failed: {e}");
                process::exit(1);
            }
        },
        Some("sign") => {
            let (Some(input), Some(output)) = (args.get(2), args.get(3)) else {
                usage();
            };
            let seed = env::var("RUSTMAIL_RELEASE_SIGNING_KEY").unwrap_or_default();
            if seed.trim().is_empty() {
                eprintln!(
                    "错误：请通过环境变量 RUSTMAIL_RELEASE_SIGNING_KEY 提供 64 位十六进制 Ed25519 私钥种子"
                );
                process::exit(2);
            }
            let data = match fs::read(input) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("读取待签名文件失败 ({input}): {e}");
                    process::exit(1);
                }
            };
            let sig = match sign_ed25519_hex(&seed, &data) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("签名失败: {e}");
                    process::exit(1);
                }
            };
            if let Err(e) = fs::write(output, format!("{sig}\n")) {
                eprintln!("写入签名文件失败 ({output}): {e}");
                process::exit(1);
            }
            println!("signed {input} -> {output}");
        }
        Some("verify") => {
            let (Some(input), Some(sig_path), Some(pubkey)) =
                (args.get(2), args.get(3), args.get(4))
            else {
                usage();
            };
            let data = match fs::read(input) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("读取文件失败 ({input}): {e}");
                    process::exit(1);
                }
            };
            let sig = match fs::read_to_string(sig_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("读取签名文件失败 ({sig_path}): {e}");
                    process::exit(1);
                }
            };
            match verify_ed25519_hex(pubkey, &data, sig.trim()) {
                Ok(()) => println!("signature verified OK"),
                Err(e) => {
                    eprintln!("验签失败: {e}");
                    process::exit(1);
                }
            }
        }
        _ => usage(),
    }
}

fn usage() -> ! {
    eprintln!("用法:");
    eprintln!("  rustmail-sign keygen");
    eprintln!("  RUSTMAIL_RELEASE_SIGNING_KEY=<64-hex> rustmail-sign sign <file> <out.sig>");
    eprintln!("  rustmail-sign verify <file> <file.sig> <pubkey-64-hex>");
    process::exit(2);
}
