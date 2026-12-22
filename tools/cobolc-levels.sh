#!/bin/bash
# tools/cobolc-levels.sh COBOLC N START OUT
#
# cobolc's row of the optimization-level run. cobolc translates the LLVM IR
# clang gives it, and what that IR looks like depends on clang's level: stack
# slots everywhere at -O0, phis, selects and odd-width integers higher up. So
# each Csmith program goes through cobolc at -O0, -O1, -O2, -O3 and -Os (c2cob
# itself always uses -O1), and all five must print the same checksum.
#
# Output has the layout of tools/cobolc-fuzz.sh, so tools/nightly.py reads it:
#   OUT/diff.log                      one line per seed (OK, SKIP, MISMATCH,
#                                     CFAIL, CRASH, TIMEOUT), then the tally
#   OUT/cobolc-KIND-seedN/            the first program of each failure
#     prog.c why.txt sig.txt creduce.min.c creduce.log
#   OUT/summary.md
# SKIP: csmith, or the native build at -O0, failed or ran over a second.
# Exit status 1 if a program failed, 2 if the harness did.
#
# Needs: a built cobolc checkout, csmith, libcsmith-dev, gcc-multilib, creduce.
#   REDUCE_SECS  time limit per reduction (default 900)
#   JOBS         parallel seeds (default nproc)
set -u
cobolc=$(cd "$1" && pwd) || exit 2
n=$2 start=$3
mkdir -p "$4"
out=$(cd "$4" && pwd)
export cobolc out
export cpp="-DCSMITH_MINIMAL -DNO_PRINTF -I $cobolc/tools/csmith -I /usr/include/csmith"

# at_level LEVEL FILE.c DIR: writes DIR/LEVEL.out; says ok, CFAIL, CRASH or TIMEOUT
at_level() {
    # clang takes the last -O it is given, and these flags come after c2cob's own
    if ! COBOLC_CPPFLAGS="$cpp -$1" "$cobolc/bin/c2cob" "$2" -o "$3/$1" > /dev/null 2> "$3/$1.err"; then
        echo CFAIL; return
    fi
    timeout 60 "$3/$1" > "$3/$1.out" 2> "$3/$1.err"
    case $? in 0) echo ok ;; 124) echo TIMEOUT ;; *) echo CRASH ;; esac
}
export -f at_level

# one SEED: every level, one line on stdout
one() {
    local seed=$1 w base l r kind="" bad=""
    w=$(mktemp -d)
    # shellcheck disable=SC2086
    if ! { csmith --seed "$seed" > "$w/s.c" && gcc -m32 -malign-double -O0 -w $cpp "$w/s.c" -o "$w/n" &&
        timeout 1 "$w/n" > /dev/null; } 2> /dev/null; then
        echo "SKIP $seed"; rm -rf "$w"; return
    fi
    base=$(at_level O0 "$w/s.c" "$w")
    [ "$base" = ok ] || { kind=$base; bad=O0; }
    for l in O1 O2 O3 Os; do
        r=$(at_level $l "$w/s.c" "$w")
        if [ "$r" = ok ] && [ "$base" = ok ] && ! cmp -s "$w/O0.out" "$w/$l.out"; then r=MISMATCH; fi
        echo "$l $r" >> "$w/levels"
        if [ "$r" != ok ] && [ -z "$kind" ]; then kind=$r; bad=$l; fi
    done
    { echo "O0 $base"; cat "$w/levels"; } > "$out/per-seed/$seed"
    if [ -n "$kind" ]; then
        cp "$w/s.c" "$out/per-seed/$seed.c"
        {
            echo "$bad: $kind"
            for l in O0 O1 O2 O3 Os; do
                echo "$l: $(head -c 200 "$w/$l.out" 2> /dev/null | tr '\n' ' ')"
            done
            grep -v "warning:" "$w/$bad.err" | head -5
        } > "$out/per-seed/$seed.why"
    fi
    echo "${kind:-OK} $seed $bad"
    rm -rf "$w"
}
export -f one

rm -rf "$out/per-seed"; mkdir -p "$out/per-seed"
make -s -C "$cobolc" all > /dev/null || exit 2
seq "$start" $((start + n - 1)) | xargs -P "${JOBS:-$(nproc)}" -I{} bash -c 'one {}' | sort -k2,2n > "$out/diff.log"
[ "$(grep -c . "$out/diff.log")" -eq "$n" ] || { echo "cobolc-levels: $(grep -c . "$out/diff.log") of $n seeds reported"; exit 2; }
if ! grep -qv '^SKIP' "$out/diff.log"; then echo "cobolc-levels: every seed was skipped"; exit 2; fi

# "O2 vs O0: 24 same, 1 MISMATCH": the lines crustsmith-diff --levels prints
for l in O1 O2 O3 Os; do
    cat "$out"/per-seed/*[0-9] | awk -v l=$l '$1 == l { k[$2 == "ok" ? "same" : $2]++ } END {
        s = ""; for (x in k) s = s (s ? ", " : "") k[x] " " x; print "      " l " vs O0: " s }'
done >> "$out/diff.log"
cat "$out/diff.log"

found=0
for kind in MISMATCH CRASH CFAIL TIMEOUT; do
    read -r seed bad < <(awk -v k=$kind '$1 == k { print $2, $3; exit }' "$out/diff.log") || continue
    found=1
    keep="$out/cobolc-${kind,,}-seed$seed"
    mkdir -p "$keep"
    cp "$out/per-seed/$seed.c" "$keep/prog.c"
    cp "$out/per-seed/$seed.why" "$keep/why.txt"
    echo "$kind [$bad vs O0]" > "$keep/sig.txt"
    [ $kind != TIMEOUT ] || continue
    command -v creduce > /dev/null || { echo "no creduce" > "$keep/creduce.log"; continue; }
    # interesting: free of undefined behaviour natively, and level $bad still
    # fails this way while its partner (O0, or O1 when O0 is the bad one) works
    good=O0; [ "$bad" != O0 ] || good=O1
    # (the function is spelled out: creduce goes through sh, and dash drops
    # exported bash functions from the environment)
    cat > "$keep/test.sh" <<EOT
#!/bin/bash
$(declare -f at_level)
gcc -m32 -malign-double -O0 -w $cpp -fsanitize=undefined -fno-sanitize-recover=all creduce.min.c -o n 2> /dev/null || exit 1
timeout 5 ./n > /dev/null 2>&1 || exit 1
[ "\$(at_level $good creduce.min.c "\$PWD")" = ok ] || exit 1
r=\$(at_level $bad creduce.min.c "\$PWD")
[ $kind = MISMATCH ] || { [ "\$r" = $kind ]; exit; }
[ "\$r" = ok ] && ! cmp -s $good.out $bad.out
EOT
    chmod +x "$keep/test.sh"
    cp "$keep/prog.c" "$keep/creduce.min.c"
    echo "== creduce $(basename "$keep"): $(cat "$keep/sig.txt")"
    # creduce works in place: cut short, it leaves the smallest program so far
    (cd "$keep" && timeout "${REDUCE_SECS:-900}" creduce --n "$(nproc)" ./test.sh creduce.min.c > creduce.log 2>&1)
    [ $? -ne 124 ] || echo "cut short after ${REDUCE_SECS:-900} s" >> "$keep/creduce.log"
    rm -f "$keep/creduce.min.c.orig"
    tail -1 "$keep/creduce.log"
done
rm -rf "$out/per-seed"

{
    echo "### cobolc vs itself across clang's optimization levels, Csmith seeds $start-$((start + n - 1))"
    echo
    echo '```'
    awk '/^[A-Z]+ [0-9]/ { k[$1]++ } END { for (x in k) print k[x], x }' "$out/diff.log"
    grep ' vs O0: ' "$out/diff.log"
    echo '```'
    for keep in "$out"/cobolc-*-seed*; do
        [ -f "$keep/creduce.min.c" ] || continue
        printf '\n<details><summary>%s: %s -> %s lines</summary>\n\n```c\n' "$(basename "$keep")" \
            "$(wc -l < "$keep/prog.c")" "$(wc -l < "$keep/creduce.min.c")"
        cat "$keep/creduce.min.c"
        printf '```\n</details>\n'
    done
} > "$out/summary.md"
exit $found
