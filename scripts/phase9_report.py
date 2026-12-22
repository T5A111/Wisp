"""Export one Wisp run or compare it with a matching 8E-4 run."""
import argparse
import csv
import json
from pathlib import Path
from statistics import median, mean


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def aggregate(folder):
    if folder.is_file():
        saved = read(folder)
        return saved["meta"], {(title.split("-")[1], title): row
                               for title, row in saved["scenes"].items()}
    meta = read(folder / "meta.json")
    groups = {}
    with (folder / "summary.csv").open(encoding="utf-8-sig", newline="") as f:
        for row in csv.DictReader(f):
            scene = row["scene"]
            prefix = f"{row['round']}-{scene}"
            samples = read(folder / (prefix + ".json"))
            if len(samples) != meta["seconds"]:
                raise ValueError(f"{prefix}: incomplete counter data")
            values = {"ready_ms": int(row["readyMs"])}
            for key in ("CPU", "GPU", "PrivateWS", "Private", "RSS", "Dedicated", "Shared"):
                data = [sample[key] for sample in samples]
                # Keep unavailable counters separate from measured zeros.
                values[key] = None if None in data else (
                    mean(data) if key in ("CPU", "GPU") else median(data))
            log = folder / (prefix + ".log")
            if meta.get("diagnostic") and not log.exists():
                raise ValueError(f"{prefix}: diagnostic missing")
            if log.exists():
                lines = log.read_text(encoding="utf-8-sig", errors="replace").splitlines()
                records = [json.loads(line[7:]) for line in lines if line.startswith("Phase9 ")]
                if len(records) != 1 or not any("test result: ok. 1 passed" in s for s in lines):
                    raise ValueError(f"{prefix}: diagnostic incomplete or failed")
                record = records[0]
                page = record["page"]
                if row["title"] != f"P9-{scene}-{page['width']}-{page['height']}-{page['dpr']}":
                    raise ValueError(f"{prefix}: diagnostic viewport mismatch")
                if scene in ("motion", "mixed", "scroll") and not page["frames"]:
                    raise ValueError(f"{prefix}: inactive animation")
                for key in ("draws", "paints", "pumps"):
                    values[key + "_per_s"] = record[key] / record["seconds"]
                values["raf_p95_ms"] = page["p95"]
            groups.setdefault((scene, row["title"]), []).append(values)
    if not groups or set(meta.get("cases", [])) - {key[0] for key in groups}:
        raise ValueError("Incomplete run")
    out = {}
    for key, rows in groups.items():
        if len(rows) != meta["rounds"]:
            raise ValueError(f"{key}: missing rounds or viewport changed")
        out[key] = {}
        for metric in rows[0]:
            data = [r.get(metric) for r in rows]
            out[key][metric] = None if None in data else round(median(data), 3)
    return meta, out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--baseline", type=Path)
    args = parser.parse_args()
    meta, results = aggregate(args.run)
    if args.baseline:
        ref, baseline = aggregate(args.baseline)
        for key in ("fixture", "cores", "seconds", "os"):
            if meta[key] != ref[key]:
                parser.error(f"{key} mismatch")
        for scene, row in results.items():
            if scene not in baseline:
                parser.error(f"{scene}: baseline missing or viewport mismatch")
            old = baseline[scene]
            for metric in ("PrivateWS", "Private", "CPU", "GPU", "ready_ms", "raf_p95_ms"):
                if old.get(metric) and row.get(metric) is not None:
                    row[metric + "_change_pct"] = round(100 * (row[metric]/old[metric]-1), 2)
    print(json.dumps({"meta":meta, "scenes":{k[1]:v for k,v in results.items()}}, indent=2))


if __name__ == "__main__":
    main()
