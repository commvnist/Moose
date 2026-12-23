#![no_main]
moose_fuzz::target!(Records(3), moose_fuzz::seals::sealed);
