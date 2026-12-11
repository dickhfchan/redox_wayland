#!/usr/bin/env bash
# coreutils-smoke [DIR]: run the common coreutils commands and compare their
# output with known-good values. Prints one line per failure, then
# "coreutils: N passed, M failed" and exits 1 if anything failed.
# Works in a scratch directory under DIR (default /tmp), removed afterwards.
# Uses only coreutils and bash: the image has no sed, and Redox has no
# /dev/fd, so bash process substitution does not work.

pass=0
fail=0

# check NAME EXPECTED CMD...: run CMD (stderr kept separately) and compare stdout
check() {
    local name=$1 expected=$2
    shift 2
    local out
    out=$("$@" 2>"$T/stderr")
    local status=$?
    if [ "$status" -eq 0 ] && [ "$out" == "$expected" ]; then
        pass=$((pass + 1))
    else
        fail=$((fail + 1))
        printf 'FAIL %s: status %s\n  expected: %q\n  got:      %q\n  stderr:   %s\n' \
            "$name" "$status" "$expected" "$out" "$(head -c 200 "$T/stderr")"
    fi
}

# check_sh NAME EXPECTED 'shell snippet'
check_sh() {
    local name=$1 expected=$2
    check "$name" "$expected" bash -c "$3"
}

T=$(mktemp -d "${1:-/tmp}/coreutils-smoke.XXXXXX") || { echo "mktemp -d failed"; exit 2; }
cd "$T" || exit 2

echo "coreutils: $(ls --version 2>&1 | head -n 1)"

# Text output and simple tools
check echo "hello world" echo hello world
check printf "a-1-b" printf '%s-%d-%s' a 1 b
check true "" true
check_sh false "1" 'false; echo $?'
check_sh test "yes" 'test 3 -gt 2 && echo yes'
check expr "7" expr 3 + 4
check seq "1 2 3" bash -c 'seq 3 | paste -sd" "'
check seq-step "10 8 6" bash -c 'seq 10 -2 6 | paste -sd" "'
check factor "84: 2 2 3 7" factor 84
check numfmt "1.0k" numfmt --to=si 1000
check yes "y y y" bash -c 'yes | head -n 3 | paste -sd" "'
check basename "file.txt" basename /a/b/file.txt
check basename-suffix "file" basename /a/b/file.txt .txt
check dirname "/a/b" dirname /a/b/file.txt

# Files: create, inspect, copy, move, link, remove
printf 'banana\napple\ncherry\napple\n' > fruit
check cat "banana
apple
cherry
apple" cat fruit
check head "banana" head -n 1 fruit
check tail "apple" tail -n 1 fruit
check wc-l "4" bash -c 'wc -l < fruit'
check wc-c "26" bash -c 'wc -c < fruit'
check sort "apple apple banana cherry" bash -c 'sort fruit | paste -sd" "'
check sort-r "cherry banana apple apple" bash -c 'sort -r fruit | paste -sd" "'
check uniq "apple banana cherry" bash -c 'sort fruit | uniq | paste -sd" "'
check uniq-c "2 apple" bash -c 'sort fruit | uniq -c | head -n 1 | tr -s " " | cut -d" " -f2-'
check tac "apple cherry apple banana" bash -c 'tac fruit | paste -sd" "'
check nl "1	banana" bash -c 'nl fruit | head -n 1 | tr -d " "'
check cut "b:c" bash -c 'echo a:b:c | cut -d: -f2-'
check tr "HELLO" bash -c 'echo hello | tr a-z A-Z'
check tr-d "hllo" bash -c 'echo hello | tr -d e'
check fold "abc def" bash -c 'echo abcdef | fold -w 3 | paste -sd" "'
echo 1 > one; echo a > a1; echo k x > jx; echo k y > jy
printf 'only1\nshared\n' > c1; echo shared > c2
check paste "1	a" paste one a1
check join "k x y" join jx jy
check comm "only1" comm -23 c1 c2
check od "0000000 141 142" bash -c 'printf ab | od -b | head -n 1 | tr -s " "'
check base64 "aGVsbG8=" bash -c 'printf hello | base64'
check base64-d "hello" bash -c 'printf aGVsbG8= | base64 -d'
check md5sum "5d41402abc4b2a76b9719d911017c592" bash -c 'printf hello | md5sum | cut -d" " -f1'
check sha256sum "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824" \
    bash -c 'printf hello | sha256sum | cut -d" " -f1'
check tee "x" bash -c 'echo x | tee teeout'
check_sh tee-out "x" 'cat teeout'

check mkdir "" mkdir -p d1/d2/d3
check_sh mkdir-exists "dir" '[ -d d1/d2/d3 ] && echo dir'
check touch "" touch d1/f
check ls "d2 f" bash -c 'ls d1 | paste -sd" "'
check cp "" cp fruit d1/fruit2
check_sh cp-content "4" 'wc -l < d1/fruit2'
check cp-r "" cp -r d1 d1copy
check_sh cp-r-content "4" 'wc -l < d1copy/fruit2'
check mv "" mv d1/fruit2 d1/moved
check_sh mv-gone "gone" '[ ! -e d1/fruit2 ] && [ -e d1/moved ] && echo gone'
check ln-s "" ln -s fruit link
check readlink "fruit" readlink link
check_sh link-follow "banana" 'head -n 1 link'
check ln-hard "" ln fruit hard
check_sh hard-links "2" 'stat -c %h fruit'
check realpath "$T/fruit" realpath link
check chmod "" chmod 640 fruit
check stat-mode "640" stat -c %a fruit
check truncate "" truncate -s 10 fruit
check_sh truncate-size "10" 'stat -c %s fruit'
check dd "" bash -c 'dd if=/dev/zero of=zeros bs=512 count=4 2>/dev/null'
check_sh dd-size "2048" 'stat -c %s zeros'
check split "" split -l 1 d1/moved part.
check_sh split-count "4" 'ls part.* | wc -l'
check du "ok" bash -c 'du -s d1 >/dev/null && echo ok'
check rm "" rm link hard zeros part.aa
check rm-r "" rm -r d1copy
check_sh rm-gone "gone" '[ ! -e d1copy ] && [ ! -e link ] && echo gone'
check rmdir "" bash -c 'mkdir empty && rmdir empty'

# System information
check pwd "$T" pwd
check whoami "root" whoami
check id-u "0" id -u
check uname "Redox" uname -s
check env "bar" bash -c 'env FOO=bar printenv FOO'
check date "1970-01-01" date -u -d @0 +%F
check sleep "" sleep 0.1
check df "ok" bash -c 'df / >/dev/null && echo ok'
check nproc "ok" bash -c '[ "$(nproc)" -ge 1 ] && echo ok'

cd / && rm -rf "$T"
echo "coreutils: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
