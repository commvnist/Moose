# What release.sh, verify-release.sh and release-log.sh have in common: who has
# to sign a release, and the list of all releases, RELEASES (docs/releases.md).
# They read it from the repository's root, whose deploy/release-signers counts.

# The files with a release's signatures. deploy/release-signers says how many.
signature_files() {
    case "$(grep '^# Needed: ' deploy/release-signers)" in
        '# Needed: 1') echo SHA256SUMS.sig ;;
        '# Needed: 2') echo SHA256SUMS.sig SHA256SUMS.sig2 ;;
        *) echo "deploy/release-signers doesn't say how many keys have to sign a release." >&2; return 1 ;;
    esac
}

# Whether as many keys as needed signed a release's SHA256SUMS, each in its file.
is_signed() { # is_signed <folder>
    local files f said by=""
    files="$(signature_files)" || return 1
    for f in $files; do
        [ -f "$1/$f" ] || { echo "$1 has no $f, so it isn't a release." >&2; return 1; }
        said="$(ssh-keygen -Y verify -f deploy/release-signers -I releases@moose -n moose-release -s "$1/$f" < "$1/SHA256SUMS" 2>&1)" \
            || { printf '%s\n' "$said" >&2; return 1; }
        printf '%s\n' "$said"
        by="$by $(printf '%s\n' "$said" | sed -n 's/.* key \(SHA256:[^ ]*\)$/\1/p')"
    done
    [ "$(printf '%s\n' $by | sort -u | grep -c .)" = "$(printf '%s\n' $files | grep -c .)" ] \
        || { echo "The signatures in $1 are by one key, and it takes another key for each." >&2; return 1; }
}

# The sum SHA256SUMS gives for a file, as install.sh and moose-host look for it.
listed_sum() { awk -v f="$2" 'substr($0, 65) == "  " f { print substr($0, 1, 64) }' "$1/SHA256SUMS"; } # listed_sum <folder> <file>
hash_of() { sha256sum < "$1" | cut -d ' ' -f 1; }

LIST_BEGIN='Moose releases, oldest first: number, version, date, SHA-256 of its SHA256SUMS, SHA-256 of the line before'

# Looks at every line of a list of releases, and gives the number and the
# SHA-256 of the last. The first line, which says what it is, is number 0.
list_end() { # list_end <file>
    local number=-1 last="" line="" whole=""
    while IFS= read -r line; do
        number=$((number + 1)) whole=""
        if [ "$number" = 0 ]; then
            [ "$line" = "$LIST_BEGIN" ] || break
        else
            printf '%s\n' "$line" | LC_ALL=C grep -Eqx "$number ((0|[1-9][0-9]{0,5})\.){2}(0|[1-9][0-9]{0,5}) [0-9]{4}-[0-9]{2}-[0-9]{2} [0-9a-f]{64} $last" || break
        fi
        last="$(printf '%s\n' "$line" | sha256sum | cut -d ' ' -f 1)"
        whole=1
    done < "$1"
    # After the last line nothing is left, and a line without its end is.
    [ -n "$whole" ] && [ -z "$line" ] || { echo "$1 isn't a whole list of releases: look at its line $((number + 1)), or the one after." >&2; return 1; }
    echo "$number $last"
}

# A release's own line, which the next release's list ends with.
own_line() { # own_line <folder>
    local end version date
    end="$(list_end "$1/RELEASES")" || return 1
    [ "$(grep '^log ' "$1/RELEASE")" = "log $end" ] || { echo "RELEASE in $1 names another list of releases than the one beside it." >&2; return 1; }
    version="$(sed -n '1s/^Moose v//p' "$1/RELEASE")"
    date="$(sed -n 's/^date //p' "$1/RELEASE")"
    echo "$((${end% *} + 1)) $version $date $(hash_of "$1/SHA256SUMS") ${end#* }"
}

# Whether one of two lists is the other with more lines.
is_one_list() { # is_one_list <file> <file>
    local a b
    a="$(wc -c < "$1")" b="$(wc -c < "$2")"
    cmp -s -n "$([ "$a" -lt "$b" ] && echo "$a" || echo "$b")" "$1" "$2"
}
