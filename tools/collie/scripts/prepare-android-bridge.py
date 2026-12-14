"""Derive the one-time legacy upgrade from the current app's manifest."""
import sys
import xml.etree.ElementTree as ET

LEGACY = "dev.collie.prototype"
NS = {"android": "http://schemas.android.com/apk/res/android"}
A = "{" + NS["android"] + "}"


def prepare(source, destination):
    ET.register_namespace("android", NS["android"])
    manifest = ET.parse(source)
    root = manifest.getroot()
    root.find("queries/package").set(A + "name", root.get("package"))
    root.set("package", LEGACY)
    permission = f"{LEGACY}.permission.MIGRATE"
    declaration = root.find(f"uses-permission[@android:name='{permission}']", NS)
    declaration.tag = "permission"
    declaration.set(A + "protectionLevel", "signature")
    app = root.find("application")
    app.set(A + "label", "Collie Classic")
    ET.SubElement(app, "provider", {
        A + "name": f"{LEGACY}.CollieMigration",
        A + "permission": permission,
        A + "authorities": f"{LEGACY}.migration",
        A + "exported": "true",
    })
    activity = app.find(f"activity[@android:name='{LEGACY}.CollieActivity']", NS)
    launcher = app.find(f"activity[@android:name='{LEGACY}.CollieStart']", NS)
    activity.set(A + "exported", "true")
    activity.extend(launcher.findall("intent-filter"))
    app.remove(launcher)
    manifest.write(destination)


if __name__ == "__main__":
    prepare(*sys.argv[1:])
