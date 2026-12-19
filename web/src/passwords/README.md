# Common passwords

`common.txt` is SecLists' `Passwords/Common-Credentials/10k-most-common.txt`
(https://github.com/danielmiessler/SecLists), copied unchanged on 2026-12-19
(SHA-256 `68782d6a4a19a4768d5f15dd66bd534e7a33055cc755411e33f16d18c50fdcce`). SecLists is under the MIT License, in `LICENSE` here.

The app refuses these as new passwords (`src/password.ts`). The file is loaded
only by the forms that choose a password, as a chunk of its own.
