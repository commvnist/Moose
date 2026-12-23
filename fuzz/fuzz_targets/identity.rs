#![no_main]
moose_fuzz::target!(Records(0), moose_fuzz::identities::identity);
