fn main() {
    match parallel_dev::preparation::cache_cli::run() {
        Ok(()) => (),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(if parallel_dev::preparation::cache_cli::is_miss(&*error) {
                2
            } else {
                1
            });
        }
    }
}
