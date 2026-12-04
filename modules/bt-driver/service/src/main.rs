//! `hearsmith-a2dp-service`: the Windows service of the experimental A2DP
//! driver. Installed and started by hearsmith-helper only on request.

fn main() {
    #[cfg(windows)]
    std::process::exit(hearsmith_a2dp::windows::service::main());
    #[cfg(not(windows))]
    {
        eprintln!("hearsmith-a2dp-service only runs on Windows");
        std::process::exit(1);
    }
}
