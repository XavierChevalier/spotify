"""Compares the medians measured by criterion with the budgets of docs/budgets.tsv."""

import json
import pathlib
import sys


def medians(directory: pathlib.Path) -> dict[str, float]:
    """Name of each benchmark, as written in the code, to its median in milliseconds."""
    found = {}
    for estimates in directory.rglob("new/estimates.json"):
        benchmark = json.loads((estimates.parent / "benchmark.json").read_text())
        median = json.loads(estimates.read_text())["median"]["point_estimate"]
        found[benchmark["full_id"]] = median / 1e6
    return found


def main() -> int:
    measured = medians(pathlib.Path(sys.argv[1]))
    over = 0
    for line in pathlib.Path(sys.argv[2]).read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        name, budget = line.rsplit("\t", 1)
        median = measured.pop(name, None)
        if median is None:
            verdict, shown = "MISSING", "-"
        else:
            verdict, shown = ("ok" if median <= float(budget) else "OVER"), f"{median:.3f}"
        over += verdict != "ok"
        print(f"{verdict:8}{shown:>10} ms of {float(budget):>8.3f}  {name}")
    for name, median in sorted(measured.items()):
        print(f"{'':8}{median:>10.3f} ms    no budget  {name}")
    return 1 if over else 0


if __name__ == "__main__":
    sys.exit(main())
