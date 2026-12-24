from pathlib import Path
import sys

from dmgbuild import build_dmg

app = Path(sys.argv[1])
build_dmg(
    sys.argv[2],
    "Molly",
    settings={
        "format": "UDZO",
        "files": [str(app)],
        "symlinks": {"Applications": "/Applications"},
        "icon": sys.argv[3],
        "background": str(Path(__file__).with_name("Installer.tiff")),
        # Reserve 400pt for the artwork even with Finder’s title and path bars.
        "window_rect": ((300, 250), (640, 460)),
        "icon_size": 120,
        "text_size": 13,
        # The six pointers in Installer.tiff converge on the folder's center.
        "icon_locations": {
            app.name: (168, 188),
            "Applications": (444, 188),
            # Keep support files clear of the artwork when Finder shows hidden files.
            ".background.tiff": (168, 528),
            ".VolumeIcon.icns": (444, 528),
        },
    },
)
