//! Hands over what was typed. All the rest is in the library.

#[cfg(target_os = "linux")]
fn main() -> moose_host::machine::real::Ended {
    use moose_host::machine::real;
    let machine = real::machine();
    real::end(moose_host::commands::main(&machine, &real::typed()))
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("moose-host runs on Linux alone.");
}
