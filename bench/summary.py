"""Averages the output of bench/run.sh over seeds."""
import collections, sys

d = collections.defaultdict(list)
for line in open(sys.argv[1]):
    f = line.rstrip("\n").split("\t")
    d[f[0], f[2]].append([float(x) for x in f[3:]])
print("| WiFi | Engine | Median delay | 95% below | At the end | Damaged |\n|---|---|---|---|---|---|")
for s in ["ethernet", "good", "bad", "awful", "recovers"]:
    for (a, e), v in sorted(d.items()):
        if a == s:
            m = [sum(c) / len(c) for c in zip(*v)]
            print(f"| {s} | {e} | {m[0]:.0f} ms | {m[1]:.0f} ms | {m[2]:.0f} ms | {m[3]:.1f}% |")
