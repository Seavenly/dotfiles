"""Stage an isolated Firebase application build, keeping client config outside the repo."""
import json
from pathlib import Path
import shutil
import sys
import xml.etree.ElementTree as ET

ANDROID = "{http://schemas.android.com/apk/res/android}"


def prepare(root, stage, config, package, library, abi):
    info = json.loads(config.read_text())
    if "private_key" in info or "client_email" in info:
        raise ValueError("Expected Firebase Android config, never server credentials")
    project = info["project_info"]
    client, = [item for item in info["client"]
               if item["client_info"]["android_client_info"]["package_name"] == package]
    values = {
        "google_app_id": client["client_info"]["mobilesdk_app_id"],
        "google_api_key": client["api_key"][0]["current_key"],
        "gcm_defaultSenderId": project["project_number"],
        "project_id": project["project_id"],
    }
    app = stage / "src/main"
    src = app / "java"
    src.mkdir(parents=True)
    android = root / "android"
    for file in (android / "push").glob("*.gradle"):
        shutil.copy(file, stage)
    (stage / "gradle.properties").write_text(
        f"collieId={package}\nandroid.useAndroidX=true\nkotlin.compiler.execution.strategy=in-process\n"
        "org.gradle.jvmargs=-Xmx1600m\n")
    for folder in (android, android / "push", root / ".deps/rune/crates/rune/android/src/main/java/dev/rune"):
        for file in folder.glob("*.kt"):
            if file.name != "NoPush.kt":
                shutil.copy(file, src)
    shutil.copytree(android / "res", app / "res")
    icon = app / "res/mipmap-nodpi"
    icon.mkdir(exist_ok=True)
    shutil.copy(root / "assets/icon.png", icon / "collie.png")
    strings = ET.Element("resources")
    for name, value in values.items():
        if not value:
            raise ValueError(f"Missing {name}")
        ET.SubElement(strings, "string", name=name, translatable="false").text = value
    folder = app / "res/values"
    folder.mkdir(exist_ok=True)
    ET.ElementTree(strings).write(folder / "firebase.xml")
    ET.register_namespace("android", ANDROID[1:-1])
    manifest = ET.parse(android / "AndroidManifest.xml")
    if manifest.getroot().attrib.pop("package") != package:
        raise ValueError("Firebase build ID must match the Collie application ID")
    app_node = manifest.find("application")
    app_node.attrib.pop(ANDROID+"extractNativeLibs", None)
    for entry in ("firebase_messaging_auto_init_enabled", "firebase_analytics_collection_enabled"):
        ET.SubElement(app_node, "meta-data", {ANDROID+"name": entry, ANDROID+"value": "false"})
    service = ET.SubElement(app_node, "service", {ANDROID+"name": "dev.collie.prototype.CollieMessaging",
                                                 ANDROID+"exported": "false"})
    ET.SubElement(ET.SubElement(service, "intent-filter"), "action",
                  {ANDROID+"name": "com.google.firebase.MESSAGING_EVENT"})
    manifest.write(app / "AndroidManifest.xml")
    native = app / "jniLibs" / abi
    native.mkdir(parents=True)
    shutil.copy(library, native / "libcollie.so")


if __name__ == "__main__":
    prepare(Path(__file__).resolve().parents[1], Path(sys.argv[1]), Path(sys.argv[2]),
            sys.argv[3], Path(sys.argv[4]), sys.argv[5])
