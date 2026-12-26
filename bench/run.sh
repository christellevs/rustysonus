#!/bin/sh
# usage: bench/run.sh [seconds] [seeds...]
# Prints: scenario, seed, engine, median delay, 95th percentile delay, final delay (ms), damaged audio (%).
set -e
cd "$(dirname "$0")/.."
SECS=${1:-60}; [ $# -gt 0 ] && shift; SEEDS=${*:-1 2}
if [ -z "$RUN_ONE" ]; then
    [ -x bench/reference/build/harness ] || sh bench/reference/build.sh
    cargo build -q --release --bin bench
fi
mkdir -p bench/out
one() {
    d=bench/out
    case $3 in
        rusty-*) ./target/release/bench ours $d "$1" "$2" "${3#rusty-}" ;;
        *) o=$d/$1-$2-$3.f32
           bench/reference/build/harness $d/in.f32 "$d/$1-$2.csv" "$o" "$3" "$2" 2>/dev/null
           ./target/release/bench score $d/in.f32 "$o" "$1	$2	sonobus-$3" ;;
    esac
}
if [ -n "$RUN_ONE" ]; then one $RUN_ONE; exit; fi
for s in ${SCENARIOS:-ethernet good bad awful recovers}; do for n in $SEEDS; do
    ./target/release/bench prepare bench/out $s $n $SECS
done; done
for s in ${SCENARIOS:-ethernet good bad awful recovers}; do for n in $SEEDS; do
    for e in ${ENGINES:-rusty-0 rusty-0.35 rusty-1 auto initauto 20 40 80}; do echo "$s $n $e"; done
done; done | xargs -P 6 -I{} env RUN_ONE="{}" sh bench/run.sh "$SECS" | sort
