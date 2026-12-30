#!/usr/bin/env python3
"""Validate the UI translation catalogues.

Checks that:
* `en.json` and `ru.json` have the same keys and no empty values;
* every `{placeholder}` used in a translation has a counterpart in the other
  language;
* every key passed to `t(...)` / `t_args(...)` exists in the catalogues, and
  every catalogue key is actually used.

Run from anywhere: `python tools/check_locales.py`.
"""

import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
LOCALES = ROOT / "resources" / "assets" / "locales"
SOURCES = [ROOT / "crates" / "uad-core" / "src", ROOT / "crates" / "uad-gui" / "src"]

# `t("key")` and `t_args(\n    "key", ...)`
KEY_CALL = re.compile(r'\b(?:t|t_args)\(\s*"([^"]+)"')
PLACEHOLDER = re.compile(r"\{([a-z_][a-z0-9_]*)\}")


def load(language):
    path = LOCALES / f"{language}.json"
    return json.loads(path.read_text(encoding="utf-8"))


def main():
    errors = []
    try:
        en = load("en")
        ru = load("ru")
    except (OSError, json.JSONDecodeError) as exc:
        print(f"ERROR: cannot read catalogues: {exc}")
        return 1

    if set(en) != set(ru):
        only_en = sorted(set(en) - set(ru))
        only_ru = sorted(set(ru) - set(en))
        errors.append(f"key sets differ: only en={only_en}, only ru={only_ru}")

    for language, catalogue in (("en", en), ("ru", ru)):
        for key, value in catalogue.items():
            if not isinstance(value, str) or not value.strip():
                errors.append(f"{language}: {key} is empty or not a string")

    for key in sorted(set(en) & set(ru)):
        en_ph = set(PLACEHOLDER.findall(en[key]))
        ru_ph = set(PLACEHOLDER.findall(ru[key]))
        if en_ph != ru_ph:
            errors.append(f"{key}: placeholders differ: en={sorted(en_ph)} ru={sorted(ru_ph)}")

    used = {}
    for source_dir in SOURCES:
        for path in source_dir.rglob("*.rs"):
            text = path.read_text(encoding="utf-8")
            for match in KEY_CALL.finditer(text):
                used.setdefault(match.group(1), set()).add(str(path.relative_to(ROOT)))

    missing = sorted(set(used) - set(en))
    if missing:
        for key in missing:
            where = ", ".join(sorted(used[key]))
            errors.append(f"missing catalogue key: {key} (used in {where})")

    unused = sorted(set(en) - set(used))
    if unused:
        print(f"WARNING: unused catalogue keys: {', '.join(unused)}")

    if errors:
        for error in errors:
            print(f"ERROR: {error}")
        return 1

    print(
        f"OK: {len(en)} keys, "
        f"{sum(len(v) for v in used.values())} usages, "
        f"{len(unused)} unused"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
