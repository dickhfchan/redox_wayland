#!/usr/bin/env bash
# Runs the programs in /usr/share/lang-test; prints PASS or FAIL and the time of each part
work="${LANG_TEST_DIR:-$HOME/lang-test}"
failed=0

step() { # NAME COMMAND...: a build step, its output only if it fails
    local name=$1 start=$SECONDS
    shift
    if "$@" > "$work/$name.log" 2>&1; then
        echo "PASS $name $((SECONDS - start)) s"
    else
        echo "FAIL $name $((SECONDS - start)) s, the end of $work/$name.log:"
        tail -n 20 "$work/$name.log"
        return 1
    fi
}

test_python() { python3 python/test.py; }
test_node() { (cd node && step npm-install npm ci --ignore-scripts --no-audit --no-fund && node test.js); }
test_rust() { (cd rust && step cargo-build cargo build --release --locked && ./target/release/rust-libs-test); }

mkdir -p "$work" && cp -r /usr/share/lang-test/* "$work/" && cd "$work" || exit 1
[ $# -gt 0 ] || set -- python node rust
for lang in "$@"; do
    case $lang in
        python | node | rust) "test_$lang" || failed=1 ;;
        *) echo "usage: lang-test [python] [node] [rust]" >&2; exit 2 ;;
    esac
done
[ $failed = 0 ] && echo "lang-test: OK" || echo "lang-test: FAILED"
exit $failed
