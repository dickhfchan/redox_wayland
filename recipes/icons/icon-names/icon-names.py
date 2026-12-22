"""icon-names.py ICONS OUT THEME...: write OUT/THEME/icon-names for each theme.

Every directory as a line ending in '/' (the theme's own is './'), followed by
the names in it, one a line."""
import os
import sys

icons, out, *themes = sys.argv[1:]
for theme in themes:
    root = os.path.join(icons, theme)
    lines = []
    for path, dirs, files in os.walk(root, onerror=lambda e: sys.exit(str(e))):
        dirs.sort()
        names = sorted(dirs + files)
        if any("\n" in name for name in names):
            sys.exit(f"{path}: a name with a line break")
        lines += [os.path.relpath(path, root) + "/", *names]
    if len(lines) < 10:
        sys.exit(f"{root}: no icons")
    os.makedirs(os.path.join(out, theme), exist_ok=True)
    with open(os.path.join(out, theme, "icon-names"), "w") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{theme}: {len(lines)} lines")
