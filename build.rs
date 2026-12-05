use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-changed=.");
    watch_dir("./android/".into());

    if std::env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|arch| arch == "wasm32")
        && std::env::var("PROFILE").is_ok_and(|profile| profile == "release")
    {
        println!("cargo::rustc-link-arg-bins=--strip-debug");
    }

    #[cfg(debug_assertions)]
    let dest = PathBuf::from(
        "../../target/dx/app/debug/android/app/app/src/main/kotlin/dev/dioxus/main".to_string(),
    );

    #[cfg(not(debug_assertions))]
    let dest = PathBuf::from(format!(
        "../../target/dx/app/release/android/app/app/src/main/kotlin/dev/dioxus/main"
    ));

    fs::create_dir_all(&dest).unwrap();
    for entry in fs::read_dir("../../android/sources").unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), dest.join(entry.file_name())).unwrap();
    }

    #[cfg(debug_assertions)]
    let res_dest = PathBuf::from("../../target/dx/app/debug/android/app/app/src/main/res");

    #[cfg(not(debug_assertions))]
    let res_dest = PathBuf::from("../../target/dx/app/release/android/app/app/src/main/res");

    let paths = [
        "mipmap-hdpi",
        "mipmap-mdpi",
        "mipmap-xhdpi",
        "mipmap-xxhdpi",
        "mipmap-xxxhdpi",
        "mipmap-anydpi-v26",
    ];

    for path in paths {
        fs::remove_dir_all(res_dest.join(path)).unwrap()
    }

    copy_dir_recursive(PathBuf::from("../../android/res"), res_dest);
}

fn watch_dir(path: PathBuf) {
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let p = entry.path();
            if p.is_dir() {
                watch_dir(p);
            } else {
                println!("cargo::rerun-if-changed={}", p.display());
            }
        }
    }
}

fn copy_dir_recursive(src: PathBuf, dst: PathBuf) {
    if src.is_dir() {
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let src_path = entry.path();
            let dest_path = dst.join(entry.file_name());
            if src_path.is_dir() {
                fs::create_dir_all(dest_path.clone()).unwrap();
                copy_dir_recursive(src_path, dest_path);
            } else {
                if let Some(parent) = dest_path.parent() {
                    fs::create_dir_all(parent).unwrap();
                }
                fs::copy(src_path, dest_path).unwrap();
            }
        }
    }
}
