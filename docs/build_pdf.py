"""Build a phone-sized PDF of docs/code-guide.md.

Usage: python docs/build_pdf.py docs/code-guide.md /tmp/guide.html
       chromium --headless=new --no-pdf-header-footer --print-to-pdf=guide.pdf file:///tmp/guide.html
Needs the `markdown` Python package.
"""
import sys, markdown
src, out = sys.argv[1], sys.argv[2]
body = markdown.markdown(open(src, encoding="utf-8").read(), extensions=["tables", "fenced_code"])
css = """
@page { size: 110mm 190mm; margin: 9mm 7mm 11mm 7mm;
        @bottom-center { content: counter(page); font-size: 8pt; color: #888; } }
body { font-family: 'Noto Sans', 'DejaVu Sans', sans-serif; font-size: 10.5pt; line-height: 1.45; color: #1a1a1a; }
h1 { font-size: 16pt; color: #0b6b2b; margin: 0 0 6pt; page-break-before: always; border-bottom: 2px solid #0b6b2b; padding-bottom: 3pt; }
h1:first-of-type { page-break-before: avoid; font-size: 18pt; }
h2 { font-size: 12.5pt; color: #0b6b2b; margin: 14pt 0 4pt; page-break-after: avoid; }
p, li { orphans: 2; widows: 2; }
code { font-family: 'Noto Sans Mono', 'DejaVu Sans Mono', monospace; font-size: 8.6pt; background: #f1f3f1; padding: 0 2px; border-radius: 2px; }
pre { background: #f4f6f4; border-left: 3px solid #0b6b2b; padding: 5pt 6pt; white-space: pre-wrap; word-break: break-word;
      font-size: 8pt; line-height: 1.3; page-break-inside: avoid; }
pre code { background: none; padding: 0; font-size: inherit; }
table { border-collapse: collapse; width: 100%; font-size: 8.8pt; margin: 6pt 0; page-break-inside: avoid; }
th, td { border: 1px solid #cfd6cf; padding: 3pt 4pt; text-align: left; vertical-align: top; }
th { background: #e6efe6; }
hr { display: none; }
"""
import re, html as H
def fit(m):
    code = H.unescape(re.sub(r"<[^>]+>", "", m.group(0)))
    longest = max((len(l) for l in code.splitlines()), default=0)
    size = max(5.6, min(8.0, 268 / (0.6 * max(longest, 1))))
    return m.group(0).replace("<pre>", f'<pre style="font-size:{size:.1f}pt">', 1)
body = re.sub(r"<pre>.*?</pre>", fit, body, flags=re.S)
html = f"<!doctype html><html lang='en'><head><meta charset='utf-8'><title>ČechŠmejd TUI: how the code works</title><style>{css}</style></head><body>{body}</body></html>"
open(out, "w", encoding="utf-8").write(html)
