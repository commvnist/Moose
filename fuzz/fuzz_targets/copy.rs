#![no_main]
moose_fuzz::target!(Records(1), moose_fuzz::server::copy);
