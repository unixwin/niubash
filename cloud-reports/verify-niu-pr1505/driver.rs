// Link against the unmodified workspace rlib. Each invocation is a fresh process.
use niubash_runtime::winuxcmd as w;
use std::{env, path::Path};

fn main() {
    let args: Vec<_> = env::args().collect();
    let arg = || Path::new(&args[2]);
    match args[1].as_str() {
        "inject" => {
            w::prepare_winuxcmd_with_override(Some(arg())).unwrap();
            println!("{}", env::var("PATH").unwrap());
        }
        "twice" => {
            for _ in 0..2 {
                w::ensure_on_path_with_override(Some(arg())).unwrap();
                println!("{}", env::var("PATH").unwrap());
            }
        }
        "version" => println!("{:?}", w::version()),
        "list" => println!("{:?}", w::list_commands()),
        "ready" => println!("{}", w::command_links_ready()),
        "resolve" => match w::resolve_winuxcmd_with_override(Some(arg())) {
            Ok(p) => println!("{}", p.display()),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        },
        "root" => println!("{}", w::installation_root(arg()).display()),
        "repair" => {
            for _ in 0..2 {
                let r = w::reconcile_env_faces(arg(), false);
                println!(
                    "created={} current={} skipped={} failed={}",
                    r.created.len(),
                    r.already_current.len(),
                    r.skipped.len(),
                    r.failed.len()
                );
            }
        }
        _ => panic!("unknown probe"),
    }
}
