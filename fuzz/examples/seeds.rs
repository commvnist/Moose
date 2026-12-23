//! Writes the inputs each target starts from, `cargo run --example seeds` in
//! this folder: at most 20 small ones per target. Everything they stand on
//! has fixed keys and times, so they change only where a format does.

use std::path::Path;

use moose_fuzz::seeds;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds");
    let mut total = 0;
    for (target, inputs, _) in seeds::all() {
        assert!(inputs.len() <= 20, "{target} has {} seeds", inputs.len());
        let folder = root.join(target);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("the seeds folder can be written");
        for (name, input) in inputs {
            total += input.len();
            std::fs::write(folder.join(name), input).expect("a seed can be written");
        }
    }
    for (target, ..) in seeds::all() {
        seeds::check(target);
    }
    assert!(total <= 200 * 1024, "the seeds take {total} bytes");
    println!("{total} bytes of seeds");
}
