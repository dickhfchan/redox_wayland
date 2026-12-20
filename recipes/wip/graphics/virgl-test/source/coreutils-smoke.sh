#!/usr/bin/env bash
# coreutils-smoke [DIR]: run the common coreutils commands and compare their
# output with known-good values. Prints one line per failure, then
# "coreutils: N passed, M failed" and exits 1 if anything failed.
# Works in a scratch directory under DIR (default /tmp), removed afterwards.
# Uses only coreutils and bash: the image has no sed, and Redox has no
# /dev/fd, so bash process substitution does not work.

pass=0
fail=0
names=""   # every check's name, for the last check

# check NAME EXPECTED CMD...: run CMD (stderr kept separately) and compare stdout
check() {
    local name=$1 expected=$2
    names="$names $name"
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
# /usr/bin/NAME where bash has a builtin of that name: the program is what is tested
check echo "hello world" /usr/bin/echo hello world
check printf "a-1-b" /usr/bin/printf '%s-%d-%s' a 1 b
check true "" /usr/bin/true
check_sh false "1" '/usr/bin/false; echo $?'
check_sh test "yes" '/usr/bin/test 3 -gt 2 && echo yes'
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
cp fruit fruit10 2>/dev/null   # a copy the later checks can rely on (fruit is truncated)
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
check pwd "$T" /usr/bin/pwd
check whoami "root" whoami
check id-u "0" id -u
check uname "Redox" uname -s
check env "bar" bash -c 'env FOO=bar printenv FOO'
check date "1970-01-01" date -u -d @0 +%F
check sleep "" sleep 0.1
check df "ok" bash -c 'df / >/dev/null && echo ok'
check nproc "ok" bash -c '[ "$(nproc)" -ge 1 ] && echo ok'

# More of the uutils multicall set: every command in /usr/bin that points at
# coreutils has a check in this file (the last check below says so)
check bracket "yes" bash -c '/usr/bin/[ 3 -gt 2 ] && echo yes'
check printenv "bar" env FOO=bar printenv FOO
check link "" link fruit linked
check_sh link-count "2" 'stat -c %h fruit'
check unlink "" unlink linked
check_sh unlink-gone "gone" '[ ! -e linked ] && echo gone'
check_sh mktemp "file" 'f=$(mktemp ./mk.XXXXXX) && [ -f "$f" ] && echo file'
check_sh mktemp-d "dir" 'd=$(mktemp -d ./mkd.XXXXXX) && [ -d "$d" ] && echo dir'
check install "" install -m 600 a1 installed
check stat-install "600" stat -c %a installed
check install-d "" install -d inst/a/b
check_sh install-d-exists "dir" '[ -d inst/a/b ] && echo dir'
check dir "d2 f moved" bash -c 'dir -1 d1 | paste -sd" "'
check vdir "3" bash -c 'vdir d1 | grep -c -e d2 -e f -e moved' 
check_sh dircolors "ok" 'dircolors -b | grep -q LS_COLORS && echo ok'
check shred "" shred -n 1 -u installed
check_sh shred-gone "gone" '[ ! -e installed ] && echo gone'
check shuf "1 2 3 4 5" bash -c 'seq 5 | shuf | sort -n | paste -sd" "'
check shuf-n "2" bash -c 'seq 5 | shuf -n 2 | wc -l'
check tsort "a b c" bash -c 'printf "a b\nb c\n" | tsort | paste -sd" "'
check expand "a   b" bash -c 'printf "a\tb\n" | expand -t 4'
check unexpand "a	b" bash -c 'printf "a       b\n" | unexpand -a'
check fmt "one two three four five six" bash -c 'printf "one two\nthree four\nfive six\n" | fmt -w 60'
check pr "banana" bash -c 'pr -t fruit10 | head -n 1'
check ptx "2" bash -c 'echo the quick | ptx | wc -l'
check csplit "2" bash -c 'printf "a\nb\nSPLIT\nc\n" > cs && csplit -s -f cs. cs /SPLIT/ && ls cs.* | wc -l'
check_sh csplit-content "SPLIT c" 'paste -sd" " cs.01'
# more pages on a terminal only (the test has none): it must at least start
check_sh more "ok" 'more --version | grep -q more && echo ok'
check nice "ok" nice -n 5 echo ok
check_sh kill-l "ok" 'kill -l | grep -q -i -e TERM && echo ok'
check_sh kill "killed" 'sleep 30 & p=$!; /usr/bin/kill "$p"; wait "$p"; [ $? -ne 0 ] && echo killed'
check_sh sleep-fraction "ok" 'sleep 0.2 && echo ok'

# Checksums and encodings of "hello"
hello() { check "$1" "$2" bash -c "printf hello | $3 | cut -d' ' -f1"; }
hello cksum 3287646509 cksum
hello sum 08403 sum
hello b2sum e4cfa39a3d37be31c59609e807970799caa68a19bfaa15135f165085e01d41a65ba1e1b146aeb6bd0092b49eac214c103ccfa3a365954bbbe52f74a2b3620c94 b2sum
hello sha1sum aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d sha1sum
hello sha224sum ea09ae9cc6768c50fcee903ed054556e5bfc8347907f12598aa24193 sha224sum
hello sha384sum 59e1748777448c69de6b800d7a33bbfb9ff1b463e44354c3553bcdb9c666fa90125a3c79f90397bdf5f6a13de828684f sha384sum
hello sha512sum 9b71d224bd62f3785d96d46ad3ea3d73319bfbc2890caadae2dff72519673ca72323c3d99ba5c11d7c7acc6e14b8c5da0c4663475c2e5c3adef46f73bcdec043 sha512sum
# uutils 0.13 has no b3sum, sha3*sum, shake*sum or hashsum: cksum -a does it
hello cksum-sha256 2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824 "cksum -a sha256 --untagged"
hello cksum-sha3 3338be694f50c5f338814986cdf0686453a888b84f424d792af4b9202398f392 "cksum -a sha3 -l 256 --untagged"
hello cksum-blake3 ea8f163db38682925e4491c5e58d4bb3506ef8c14eb78a86e908c5624a67200f "cksum -a blake3 --untagged"
check base32 "NBSWY3DP" bash -c 'printf hello | base32'
check base32-d "hello" bash -c 'printf NBSWY3DP | base32 -d'
check basenc "68656C6C6F" bash -c 'printf hello | basenc --base16'

# The Redox coreutils (separate programs; shutdown is left out: it would end the run)
check which "/usr/bin/ls" which ls
check_sh chown "1:1" 'chown 1:1 fruit10 && stat -c %u:%g fruit10'
check_sh ps "ok" 'ps | grep -q . && echo ok'
check_sh free "ok" 'free | grep -q -i mem && echo ok'
check_sh uptime "ok" 'uptime | grep -q . && echo ok'
check_sh time "ok" '/usr/bin/time true 2>/dev/null >/dev/null; [ $? -eq 0 ] && echo ok'
check_sh clear "ok" 'clear >/dev/null && echo ok'
check_sh reset "ok" 'reset >/dev/null && echo ok'

# Nothing shipped goes unchecked: each name linked to the multicall binary
# has a check named after it (NAME or NAME-something; "[" is "bracket")
unchecked=""
links=0
for f in /usr/bin/*; do
    n=${f##*/}
    case "$(readlink "$f" 2>/dev/null)" in coreutils|*/coreutils) ;; *) continue ;; esac
    links=$((links + 1))
    [ "$n" != "[" ] || n=bracket
    case " $names " in *" $n "*|*" $n-"*) ;; *) unchecked="$unchecked $n" ;; esac
done
check all-commands-checked "" echo -n "${unchecked# }"
# and the search above did find the links (it would pass on none)
check_sh multicall-links "ok" "[ $links -ge 80 ] && echo ok"

cd / && rm -rf "$T"
echo "coreutils: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
