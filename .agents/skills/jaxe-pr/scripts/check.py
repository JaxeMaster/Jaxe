"""Read-only preflight for new Jaxe PR drafts. No git or network operations."""

import argparse
import re
from pathlib import Path


def check(branch, title, body, performance):
    if not re.fullmatch(r"(fix|perf|feat|test|docs|refactor|build|chore)/[a-z0-9]+(?:-[a-z0-9]+)*", branch):
        yield "Use type/lowercase-hyphenated-topic for new branches."
    if (
        len(title.split()) < 2
        or not title[0].isupper()
        or title.endswith(".")
        or "\n" in title
        or title != title.strip()
        or title.lower().startswith(("wip ", "todo "))
    ):
        yield "Give a sentence-case action and effect without a trailing period."
    required = ["Problem", "Change", "Verification", "Risks and rollback"]
    if performance or branch.startswith("perf/"):
        required.insert(3, "Performance")
    # Examples in comments or fenced snippets do not fill out a draft.
    visible = re.sub(r"<!--.*?(?:-->|\Z)", "", body, flags=re.DOTALL)
    visible = re.sub(r"(?ms)^ *(```|~~~).*?(?:^ *\1[^\n]*|\Z)", "", visible)
    headings = list(re.finditer(r"(?m)^##[ \t]+(.+?)\s*$", visible))
    expected_order = [h[1].strip() for h in headings if h[1].strip() in required]
    if sorted(expected_order) == sorted(required) and expected_order != required:
        yield "Use section order " + " / ".join(required) + "."
    for section in required:
        matches = [i for i, h in enumerate(headings) if h[1].strip() == section]
        if len(matches) != 1:
            yield f"Expected one ## {section} section."
            continue
        i = matches[0]
        end = headings[i + 1].start() if i + 1 < len(headings) else len(visible)
        value = visible[headings[i].end() : end].strip()
        if not re.search(r"\w", value) or re.fullmatch(
            r"(?i)[\W_]*(todo|tbd|n/a|pending|fill in)[\W_]*", value
        ):
            yield f"Fill in ## {section} with evidence or an explicit limitation."
    # Inspect the entire payload including hidden comments. Do not echo matches.
    if re.search(
        r"(?i)(?:\b[a-z]:[\\/]|/home/|/Users/|file://|\\\\[^\\\s]+\\|"
        r"[?&](?:sig|signature|token|X-Amz-Signature)=|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_)",
        title + "\n" + body,
    ):
        yield "Remove local paths, private links or credentials before sharing."


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--branch", required=True)
    parser.add_argument("--title", required=True)
    parser.add_argument("--body", required=True, type=Path)
    parser.add_argument("--performance", action="store_true")
    args = parser.parse_args()
    try:
        problems = list(
            check(args.branch, args.title, args.body.read_text(encoding="utf-8-sig"), args.performance)
        )
    except (OSError, UnicodeError) as exc:
        parser.error(str(exc))
    for problem in problems:
        print(problem)
    if not problems:
        print("Draft structure checked. Verify the claims, privacy and head revision separately.")
    return int(bool(problems))


if __name__ == "__main__":
    raise SystemExit(main())
