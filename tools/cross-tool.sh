#!/bin/sh
# tools/cross-tool.sh COMPILER N START OUT
#
# Runs N crustsmith programs (seeds START..) through GnuCOBOL (the reference)
# and COMPILER (gcobol, cobol2rust, ferrobol or ourobol) with crustsmith-diff,
# then shrinks the first program of each failure kind with cobreduce, using
# `crustsmith-diff --judge ... --same-sig` as the interestingness test.
#
# With LEVELS set (all, or a list such as O0,O2) there is no reference: COMPILER
# (or gnucobol) is compared with itself at those optimization levels
# (crustsmith-diff --levels). Exit status 3 then means it has no levels.
#
# Everything lands under OUT/: diff.log, one directory per kept failure
# (prog.cbl, sig.txt, cobreduce.min.cbl, cobreduce.log, both outputs) and
# summary.md. Exit status: crustsmith-diff's (1 if a bug outcome was seen).
#
# Tools come from the environment, as crustsmith-diff reads them:
#   CRUSTSMITH_DIFF  crustsmith-diff binary (default target/release/crustsmith-diff)
#   COBREDUCE        path to cobreduce.py (no reduction without it)
#   COBC GCOBOL COBOL2RUST FERROBOL OUROBOL PYTHON RUSTC CC
#   REDUCE_SECS      time limit per reduction (default 900)
set -u
compiler=$1 n=$2 start=$3 out=$4
root=$(cd "$(dirname "$0")/.." && pwd)
diff=${CRUSTSMITH_DIFF:-$root/target/release/crustsmith-diff}
case $diff in /*) ;; *) diff=$(pwd)/$diff ;; esac
python=${PYTHON:-python3}
levels=${LEVELS:+--levels $LEVELS}
mkdir -p "$out"
out=$(cd "$out" && pwd)

"$diff" "$n" "$start" --compilers "$compiler" $levels --work "$out/work" --no-minimize \
    > "$out/diff.log" 2>&1
status=$?
cat "$out/diff.log"

reduced=0
for dir in "$out"/work/"$compiler"-*-seed*; do
    [ -f "$dir/prog.cbl" ] || continue
    name=$(basename "$dir")
    keep="$out/$name"
    rm -rf "$keep"; cp -r "$dir" "$keep"
    "$diff" --judge "$keep/prog.cbl" --compiler "$compiler" $levels --save-sig "$keep/sig.txt" \
        --work "$keep/judge" > "$keep/judge.log" 2>&1
    if [ -z "${COBREDUCE:-}" ]; then
        continue
    fi
    # reducing needs only the two levels that disagree, "[O2 vs O0; ..." in the
    # signature (any two do when every level fails alike, "[- vs O0; ...")
    pair=$levels
    if [ -n "$levels" ]; then
        # shellcheck disable=SC2046
        set -- $(sed -n 's/.*\[\([^ ]*\) vs \([^;]*\);.*/\1 \2/p' "$keep/sig.txt")
        case $1 in -) [ "$2" = O1 ] && set -- O0 O1 || set -- O1 "$2" ;; esac
        pair="--levels $2,$1"
    fi
    # the test cobreduce runs in a fresh directory holding prog.cbl
    cat > "$keep/test.sh" <<EOF
#!/bin/sh
exec "$diff" --judge prog.cbl --compiler $compiler $pair --same-sig "$keep/sig.txt" --work "\$PWD/judge" >/dev/null 2>&1
EOF
    chmod +x "$keep/test.sh"
    echo "== cobreduce $name: $(cat "$keep/sig.txt")"
    timeout "${REDUCE_SECS:-900}" "$python" "$COBREDUCE" "$keep/test.sh" "$keep/prog.cbl" \
        -o "$keep/cobreduce.min.cbl" -j "$(nproc)" --timeout 120 \
        > "$keep/cobreduce.log" 2>&1
    rc=$?
    tail -1 "$keep/cobreduce.log"
    if [ $rc -eq 0 ] && [ -f "$keep/cobreduce.min.cbl" ]; then
        reduced=$((reduced + 1))
        "$diff" --judge "$keep/cobreduce.min.cbl" --compiler "$compiler" $levels \
            --work "$keep/judge" > "$keep/cobreduce.min.outcome" 2>&1
    else
        echo "cobreduce exit $rc" >> "$keep/cobreduce.log"
    fi
done
rm -rf "$out/work"
against=GnuCOBOL
[ -z "$levels" ] || against="itself across optimization levels"

{
    echo "### $compiler vs $against, seeds $start-$((start + n - 1))"
    echo
    echo '```'
    sed -n '/seeds from/,$p' "$out/diff.log" | grep -v '^work dir:'
    echo '```'
    for keep in "$out"/"$compiler"-*-seed*; do
        [ -d "$keep" ] || continue
        lines=$(wc -l < "$keep/prog.cbl")
        if [ -f "$keep/cobreduce.min.cbl" ]; then
            min="cobreduce: $lines -> $(wc -l < "$keep/cobreduce.min.cbl") lines"
        else
            min="not reduced ($(tail -1 "$keep/cobreduce.log" 2>/dev/null || echo "no cobreduce"))"
        fi
        echo "- \`$(basename "$keep")\`: $(head -1 "$keep/judge.log" | sed 's/^[^:]*: //'); $min"
    done
    if [ -n "$(ls -d "$out"/"$compiler"-*-seed* 2>/dev/null)" ]; then
        for keep in "$out"/"$compiler"-*-seed*; do
            [ -f "$keep/cobreduce.min.cbl" ] || continue
            echo
            echo "<details><summary>$(basename "$keep") reduced</summary>"
            echo
            echo '```cobol'
            cat "$keep/cobreduce.min.cbl"
            echo '```'
            echo "</details>"
        done
    fi
} > "$out/summary.md"
exit $status
