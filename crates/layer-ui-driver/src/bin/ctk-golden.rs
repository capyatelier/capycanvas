use layer_ui_driver::golden;
use std::path::Path;

const USAGE: &str = "usage: ctk-golden capture DIR [JOBS] | capture-one DIR CONFIG SCENE SHARD/COUNT | diff BASE NEW [ACCEPTED]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if std::env::var_os("CAPY_NATIVE_TEST_THEME").is_some() {
        eprintln!("unset CAPY_NATIVE_TEST_THEME: themes are set per capture");
        std::process::exit(2);
    }
    let result = match words.as_slice() {
        ["capture", dir, rest @ ..] => std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| {
            let jobs = rest.first().and_then(|j| j.parse().ok()).unwrap_or(8);
            golden::capture_all(Path::new(dir), &exe, jobs)
                .map(|n| println!("{n} states captured in {dir}"))
        }),
        ["capture-one", dir, config, scene, shard] => {
            let (index, count) = shard.split_once('/').and_then(|(i, n)| Some((i.parse().ok()?, n.parse().ok()?))).unwrap_or((0, 1));
            golden::capture_one(Path::new(dir), config, scene, index, count).map(|n| println!("{n}"))
        }
        ["diff", base, new, rest @ ..] => {
            let accepted = golden::read_accepted(rest.first().map(Path::new));
            let (report, differing) = golden::diff(Path::new(base), Path::new(new), &accepted);
            print!("{report}");
            if differing > 0 {
                std::process::exit(1);
            }
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    };
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(2);
    }
}
