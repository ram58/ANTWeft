"""Rewrites README.md's relative links to absolute GitHub URLs, for PyPI's project page.

PyPI shows the README as the project description but has no repository files or heading ids, so
`[x](examples/foo)` and `[x](#section)` would be dead there. Run before building a release; fails if any
relative link is left. Usage: python .github/pypi_readme.py <git ref, e.g. v0.1.2>
"""

import re
import sys

REPO = "https://github.com/ram58/ANTWeft"
ref = sys.argv[1] if len(sys.argv) > 1 else "main"
text = open("README.md", encoding="utf-8").read()


def absolute(m):
    target = m.group(1)
    if re.match(r"[a-z][a-z0-9+.-]*:", target):  # https:, mailto:, ...
        return m.group(0)
    if target.startswith("#"):
        return f"]({REPO}{target}"  # the repository page shows the README with heading anchors
    return f"]({REPO}/blob/{ref}/{target}"  # GitHub redirects blob/ to tree/ for folders


# Markdown links and images: ](target) or ](target "title")
text = re.sub(r"\]\(([^)\s]+)", absolute, text)
left = [t for t in re.findall(r"\]\(([^)\s]+)", text) if not re.match(r"[a-z][a-z0-9+.-]*:", t)]
if left:
    sys.exit(f"relative links left in README.md: {left}")
open("README.md", "w", encoding="utf-8").write(text)
print(f"README.md: links point at {REPO} ({ref})")
