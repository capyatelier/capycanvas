import hashlib
import json
import math
from collections import Counter
from pathlib import Path

from PIL import Image, ImageDraw

from parity_elements import match_elements
from parity_metrics import RasterMetrics, bounds_metric, font_size_units, font_style_key


ALLOWLIST = Path(__file__).with_name("parity_allowlist.json")
SELECTOR = ("workspace", "theme", "state", "element", "metric")


def read_allowlist(path=ALLOWLIST):
    data = json.loads(Path(path).read_text())
    if not isinstance(data, list):
        raise ValueError("The parity allowlist must be a JSON array")
    exceptions = {}
    for rule in data:
        if not isinstance(rule, dict) or set(rule) != {*SELECTOR, "maximum", "reason", "evidence", "reviewer"}:
            raise ValueError("Invalid parity exception fields")
        key = tuple(rule[field] for field in SELECTOR)
        if not all(isinstance(s, str) and s.strip() and not any(c in s for c in "*?") for s in key):
            raise ValueError("Each parity exception needs an exact element and capture")
        if key in exceptions or rule["reviewer"] != "Root" or not all(isinstance(rule[k], str) and rule[k].strip() for k in ("reason", "evidence")):
            raise ValueError(f"Missing review or duplicate parity exception: {key}")
        limit = rule["maximum"]
        if rule["metric"] not in ("interior_fraction", "local_fraction") or isinstance(limit, bool) or not isinstance(limit, (float, int)) or not 0 < limit < 1:
            raise ValueError(f"Expected a bounded engine raster exception: {key}")
        exceptions[key] = rule
    return exceptions


def write_sheet(path, columns, *, min_width=0):
    widths = [max(min_width, img.width if img is not None else min_width) for _, img in columns]
    height = max((img.height for _, img in columns if img is not None), default=1)
    sheet = Image.new("RGB", (sum(widths), height + 32), (24, 24, 28))
    draw = ImageDraw.Draw(sheet)
    left = 0
    for (label, img), width in zip(columns, widths):
        draw.text((left + 5, 9), label, fill=(240, 240, 245))
        if img is not None:
            sheet.paste(img, (left, 32))
        left += width
    path.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(path)


def element_sheet(folder, gtk_img, gpu_img, raster, bounds, scale):
    if all(bounds):
        images = raster.crops(*bounds)
    else:
        images = []
        for img, rect in zip((gtk_img, gpu_img), bounds):
            if rect is None:
                images.append(None)
            else:
                x, y, w, h = rect
                images.append(img.crop((math.floor(x*scale), math.floor(y*scale), math.ceil((x+w)*scale), math.ceil((y+h)*scale))))
        images.append(None)
    digest = hashlib.sha256()
    for img in images:
        digest.update(str((img.size, img.mode) if img is not None else None).encode())
        if img is not None:
            digest.update(img.tobytes())
    path = folder / (digest.hexdigest() + ".png")
    if not path.exists():
        columns = [(label if img is not None else label + " absent", img)
                   for label, img in zip(("GTK", "GPU", "Difference"), images)]
        write_sheet(path, columns, min_width=85)
    return path


def measurement(value, limit):
    return {"value": value, "limit": limit, "passed": value <= limit}


def _verified_font(gtk, gpu, controls):
    if not gtk or not gpu or not (gtk.get("text") or gpu.get("text")):
        return None, None
    text = gtk.get("text")
    if not text or gpu.get("text") != text:
        return None, "Different native text"
    if not gtk.get("text_bounds") or not gpu.get("text_bounds"):
        return None, "Missing native text bounds"
    weight = gtk.get("font_weight")
    units = font_size_units(gtk.get("font_size"))
    if units is None or weight is None or gpu.get("font_weight") is None or gpu.get("font_size") is None:
        return None, "Missing native font style"
    if units != font_size_units(gpu["font_size"]) or weight != gpu["font_weight"]:
        return None, "Different native font sizes or weights"
    font = (controls or {}).get(font_style_key(units, weight))
    if not font or font.get("status") != "measured":
        return None, "No measured control for this style"
    if (gtk.get("font_family") != font["family"] or gtk.get("font_sha256") != font["font_sha256"]
            or gpu.get("font_family") != font["gpu_requested_family"]
            or "font_sha256" in gpu and gpu["font_sha256"] != font["font_sha256"]):
        return None, "Native font face does not match the measured control"
    missing = set(text) - set(font["verified_chars"])
    if missing:
        return None, "Unverified glyphs: " + "".join(sorted(missing))
    return font, None


def judge_pair(gtk_capture, gpu_capture, gtk_image, gpu_image, *, workspace, theme, state, scale,
               calibration, exceptions, sheets_dir=None):
    raster = RasterMetrics(gtk_image, gpu_image, scale)
    pairs = match_elements(gtk_capture, gpu_capture)
    fonts = {}
    font_rejections = {}
    for pair in pairs:
        gtk, gpu = pair["gtk"], pair["gpu"]
        font, reason = _verified_font(gtk, gpu, calibration)
        if reason:
            font_rejections[pair["id"]] = reason
        if font is not None:
            fonts[pair["id"]] = font["weight"]
            raster.prime_text(gtk["bounds"], gpu["bounds"], gtk_text_bounds=gtk["text_bounds"],
                              gpu_text_bounds=gpu["text_bounds"], calibration=font)
    elements = []
    for pair in pairs:
        gtk, gpu = pair["gtk"], pair["gpu"]
        bounds = [side["bounds"] if side and side.get("source")!="unmeasured paint" else None for side in (gtk,gpu)]
        missing_paint = [host for host,side in (("GTK",gtk),("GPU",gpu)) if side and side.get("source")=="unmeasured paint"]
        if missing_paint:
            metrics = {"paint_bounds_observed": {"value": missing_paint, "limit": "measured", "passed": False}}
        elif gtk is None or gpu is None:
            metrics = {"presence": {"value": "GPU only" if gtk is None else "GTK only", "limit": "both", "passed": False}}
        else:
            is_text = bool(pair.get("text") or gtk.get("text") or gpu.get("text"))
            if pair.get("geometry_only"):
                metrics = {"bounds_px": bounds_metric(bounds)}
            else:
                metrics = raster.measure(*bounds, text=is_text, gtk_text_bounds=gtk.get("text_bounds"),
                                         gpu_text_bounds=gpu.get("text_bounds"), gtk_baseline=gtk.get("baseline"),
                                         gpu_baseline=gpu.get("baseline"))
                if is_text and gtk.get("text") != gpu.get("text"):
                    metrics["text_content"] = {"value": [gtk.get("text"), gpu.get("text")], "limit": "equal", "passed": False}
            if gtk.get("a11y_bounds") and gpu.get("a11y_bounds"):
                raw = [side["a11y_bounds"] for side in (gtk, gpu)]
                delta = max(abs(a-b) for a, b in zip(*raw))
                metrics["accessible_bounds_px"] = {**measurement(delta, 1), "bounds": raw}
        element = {"id": pair["id"], "role": pair["role"], "gtk_bounds": bounds[0], "gpu_bounds": bounds[1],
                   "bounds_sources": [side.get("source") if side else None for side in (gtk, gpu)],
                   "metrics": metrics, "status": "pass"}
        if wrappers := (gtk or {}).get("native_wrappers"):
            element["gtk_wrappers"] = wrappers
        if pair.get("geometry_only"):
            element["comparison"] = "geometry"
        if gtk and gpu and not missing_paint and is_text:
            element["text"] = [gtk.get("text"), gpu.get("text")]
            element["font_control_weight"] = fonts.get(pair["id"])
            if pair["id"] in font_rejections:
                element["font_control_reason"] = font_rejections[pair["id"]]
        for metric, result in metrics.items():
            if result["passed"]:
                continue
            rule = exceptions.get((workspace, theme, state, pair["id"], metric))
            if rule and isinstance(result["value"], (int, float)) and result["value"] <= rule["maximum"]:
                result["exception"] = rule
                if element["status"] == "pass":
                    element["status"] = "accepted"
            else:
                element["status"] = "fail"
        if sheets_dir is not None and element["status"] != "pass" and not pair.get("geometry_only") and not missing_paint:
            element["sheet"] = "elements/" + element_sheet(sheets_dir, gtk_image, gpu_image, raster, bounds, scale).name
        elements.append(element)
    return {"workspace": workspace, "theme": theme, "state": state, "scale": scale, "elements": elements}


def verdict(judgments, acquisition_complete, expected_pairs, evidence_issues=()):
    counts = Counter()
    groups = Counter()
    ranked = []
    gaps = list(evidence_issues)
    if not acquisition_complete:
        gaps.append("capture incomplete")
    if not expected_pairs or len(judgments) != expected_pairs:
        gaps.append("paired hosts required for every requested cell")
    for cell in judgments:
        workspace, theme, state = (cell[k] for k in ("workspace", "theme", "state"))
        if not cell["elements"]:
            gaps.append(f"{workspace}/{theme}/{state}: no comparable elements")
        for element in cell["elements"]:
            status = element["status"]
            counts[status] += 1
            if status == "fail":
                groups[workspace, theme, state] += 1
            for metric, result in element["metrics"].items():
                if result["passed"]:
                    continue
                value, limit = result["value"], result["limit"]
                severity = (value / limit if isinstance(limit, (float, int)) and limit > 0 and isinstance(value, (float, int))
                            else None)
                ranked.append({"workspace": workspace, "theme": theme, "state": state, "element": element["id"],
                               "metric": metric, "value": value, "limit": limit, "severity": severity,
                               "sheet": element.get("sheet"), "accepted": bool(result.get("exception"))})
    ranked.sort(key=lambda r: (r["accepted"], -(r["severity"] if r["severity"] is not None else math.inf),
                               r["workspace"], r["theme"], r["state"], r["element"], r["metric"]))
    return {"status": "incomplete" if gaps else "fail" if counts["fail"] else "pass", "issues": gaps,
            "passed_elements": counts["pass"], "failed_elements": counts["fail"], "accepted_elements": counts["accepted"],
            "failed_groups": [dict(workspace=w, theme=t, state=s, count=n) for (w,t,s),n in groups.most_common()],
            "differences": ranked}


def review_markdown(result):
    lines = [f"**Verdict: {result['status'].upper()}** · {result['failed_elements']} failed element occurrences · "
             f"{result['accepted_elements']} with a reviewed exception", ""]
    if result["issues"]:
        lines.extend([*("- " + issue for issue in result["issues"]), ""])
    totals = Counter()
    for group in result["failed_groups"]:
        totals[group["workspace"], group["theme"]] += group["count"]
    if totals:
        lines.extend(["| Workspace | Theme | Failed elements |", "|---|---|---:|"])
        lines.extend(f"| {workspace} | {theme} | {count} |" for (workspace, theme), count in sorted(totals.items()))
        lines.append("")
    if result["differences"]:
        lines.extend(["## Ranked element differences", "", "| Workspace | Theme | State | Element | Metric | Observed | Limit | Review |",
                      "|---|---|---|---|---|---:|---:|---|"])
        for row in result["differences"]:
            value = row["value"]
            observed = f"{value:.4g}" if isinstance(value, float) else str(value).replace("|", "\\|")
            link = f"[GTK · GPU · diff]({row['sheet']})" if row["sheet"] else ""
            if row["accepted"]:
                link += " (accepted)"
            element = row["element"].replace("|", "\\|")
            lines.append(f"| {row['workspace']} | {row['theme']} | {row['state']} | {element} | {row['metric']} | {observed} | {row['limit']} | {link} |")
        lines.append("")
    return lines
