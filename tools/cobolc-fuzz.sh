#!/bin/sh
# tools/cobolc-fuzz.sh COBOLC N START OUT
#
# cobolc's row on the cross-tool board. cobolc compiles C, not COBOL, so
# crustsmith's programs can't go through it; its fuzzer is Csmith, and its
# reference is native gcc (ILP32: gcc -m32 -malign-double). This runs
# cobolc's own tools/fuzz.sh for N seeds from START, then keeps the first
# program of each failure signature in the same layout tools/cross-tool.sh
# uses, so tools/nightly.py treats both alike:
#
#   OUT/diff.log                       fuzz.sh's log (OK/SKIP/MISMATCH/CFAIL/CRASH/TIMEOUT SEED ...)
#   OUT/cobolc-KIND-seedN/prog.c       the Csmith program
#   OUT/cobolc-KIND-seedN/why.txt      fuzz.sh's reason (both outputs, or the error)
#   OUT/cobolc-KIND-seedN/sig.txt      the failure's signature
#   OUT/cobolc-KIND-seedN/creduce.min.c   creduce's result (partial if it ran out of time)
#   OUT/summary.md
#
# Reduction uses creduce with a test that builds the native side under
# -fsanitize=undefined (CLAUDE.md in cobolc: without it creduce "fixes" a
# mismatch with an out-of-bounds read). TIMEOUTs are reported, never reduced.
# Needs: a built cobolc checkout, csmith, libcsmith-dev, gcc-multilib, creduce
# (and clang-format, which creduce checks for before it starts).
#   REDUCE_SECS  time limit per reduction (default 900)
#   JOBS         parallel seeds (default nproc)
set -u
cobolc=$(cd "$1" && pwd) n=$2 start=$3 out=$4
mkdir -p "$out"
out=$(cd "$out" && pwd)
last=$((start + n - 1))
cpp="-DCSMITH_MINIMAL -DNO_PRINTF -I $cobolc/tools/csmith -I /usr/include/csmith"

rm -rf "$cobolc/build/fuzz"
JOBS=${JOBS:-$(nproc)} "$cobolc/tools/fuzz.sh" "$n" "$start" > "$out/diff.log.tmp" 2>&1
status=$?
# fuzz.sh prints only the failures; its every-seed log is build/fuzz/last-run.log,
# in completion order: sort it by seed so it reads like crustsmith-diff's
grep -E '^[A-Z]+ [0-9]+' "$cobolc/build/fuzz/last-run.log" | sort -k2,2n > "$out/diff.log"
grep seeds "$out/diff.log.tmp" | tail -1 >> "$out/diff.log"
rm -f "$out/diff.log.tmp"
cat "$out/diff.log"
[ $status -eq 0 ] || { echo "cobolc-fuzz: tools/fuzz.sh failed ($status)"; exit 2; }

# signature: the kind, plus the first line of the reason with numbers and
# hex runs folded, for compile failures and crashes (a mismatch's reason is
# two checksums, so every mismatch is one signature until reduced)
sig_of() { # KIND WHYFILE
    case $1 in
        MISMATCH|TIMEOUT) echo "$1" ;;
        *) echo "$1 $(head -1 "$2" | sed -E 's/0x[0-9a-fA-F]+/N/g; s/[0-9]+/N/g; s/  +/ /g' | cut -c1-160)" ;;
    esac
}

found=0
seen=""
for kind in MISMATCH CRASH CFAIL TIMEOUT; do
    for seed in $(awk -v k=$kind '$1 == k { print $2 }' "$out/diff.log"); do
        [ -f "$cobolc/build/fuzz/$seed.c" ] || continue
        found=1
        sig=$(sig_of $kind "$cobolc/build/fuzz/$seed.why")
        case "$seen" in *"|$sig|"*) continue ;; esac
        seen="$seen|$sig|"
        lower=$(echo $kind | tr A-Z a-z)
        keep="$out/cobolc-$lower-seed$seed"
        mkdir -p "$keep"
        cp "$cobolc/build/fuzz/$seed.c" "$keep/prog.c"
        cp "$cobolc/build/fuzz/$seed.why" "$keep/why.txt"
        echo "$sig" > "$keep/sig.txt"
        echo "seed $seed cobolc: $kind $(head -1 "$keep/why.txt")" >> "$out/kept.log"
    done
done

# reduce each kept program (not TIMEOUTs)
for keep in "$out"/cobolc-*-seed*; do
    [ -d "$keep" ] || continue
    case $(basename "$keep") in cobolc-timeout-*) continue ;; esac
    command -v creduce > /dev/null || { echo "no creduce" > "$keep/creduce.log"; continue; }
    kind=$(cut -d' ' -f1 "$keep/sig.txt")
    cat > "$keep/test.sh" <<EOF
#!/bin/sh
# interesting: UB-free natively, and cobolc still fails the same way ($kind)
cpp="$cpp"
gcc -m32 -malign-double -O0 -w \$cpp -fsanitize=undefined -fno-sanitize-recover=all creduce.min.c -o n 2>/dev/null || exit 1
timeout 5 ./n > n.out 2>/dev/null || exit 1
if ! COBOLC_CPPFLAGS="\$cpp" "$cobolc/bin/c2cob" creduce.min.c -o c > /dev/null 2> err; then
    [ $kind = CFAIL ] || exit 1
    sig="CFAIL \$(grep -v "warning:\|^ *[0-9]* |\|^ *|\|note:\|generated\.\$\|^In file\|^ *from " err | head -1 | sed -E 's/0x[0-9a-fA-F]+/N/g; s/[0-9]+/N/g; s/  +/ /g' | cut -c1-160)"
    [ "\$sig" = "\$(cat "$keep/sig.txt")" ]; exit \$?
fi
[ $kind = CFAIL ] && exit 1
timeout 60 ./c > c.out 2>/dev/null; rc=\$?
[ \$rc -eq 124 ] && exit 1
if [ $kind = CRASH ]; then [ \$rc -ne 0 ]; exit \$?; fi
[ \$rc -eq 0 ] && ! cmp -s n.out c.out
EOF
    chmod +x "$keep/test.sh"
    cp "$keep/prog.c" "$keep/creduce.min.c"
    echo "== creduce $(basename "$keep"): $(cat "$keep/sig.txt")"
    # creduce works on the file in place, so a reduction cut short still
    # leaves the smallest program it had reached
    (cd "$keep" && timeout "${REDUCE_SECS:-900}" creduce --n "$(nproc)" \
        ./test.sh creduce.min.c > creduce.log 2>&1)
    rc=$?
    [ $rc -eq 124 ] && echo "cut short after ${REDUCE_SECS:-900} s" >> "$keep/creduce.log"
    rm -f "$keep"/creduce.min.c.orig
    tail -1 "$keep/creduce.log"
done

{
    echo "### cobolc vs gcc -m32, Csmith seeds $start-$last"
    echo
    echo '```'
    tail -1 "$out/diff.log"
    [ -f "$out/kept.log" ] && cat "$out/kept.log"
    echo '```'
    for keep in "$out"/cobolc-*-seed*; do
        [ -f "$keep/creduce.min.c" ] || continue
        echo
        echo "<details><summary>$(basename "$keep"): $(wc -l < "$keep/prog.c") -> $(wc -l < "$keep/creduce.min.c") lines</summary>"
        echo
        echo '```c'
        cat "$keep/creduce.min.c"
        echo '```'
        echo "</details>"
    done
} > "$out/summary.md"
[ $found -eq 1 ] && exit 1
exit 0
