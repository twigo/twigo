fn main() {
    #[expect(
        clippy::disallowed_methods,
        reason = "joined at once by the macro's own code: a panic of the thread that makes the context ends the process with exit 101"
    )]
    let context = tauri::generate_context!();
    twigo_bench_ipc::run(context);
}
