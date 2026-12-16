"""Run disposable HQ services with isolated provider processes."""
import sys


def fixture_host(repo, root):
    """Give both the disposable HQ and its resume-ticket child the same provider fixtures."""
    source = repo / "hq-host.py"
    if not sys.platform.startswith("linux"):
        return source
    # The real host correctly fences unreadable Codex and Claude processes,
    # including the editor running this test under the same account. Only our
    # scripts represent providers in the fixture. Keep live, outside-Rex and
    # unidentified fixture processes in the real duplicate detection path.
    wrapper = root / "hq-host.py"
    wrapper.write_text(f"""
import os, sys
from pathlib import Path
sys.path.insert(0, {str(repo)!r})
import hq_conversations

provider_process = hq_conversations.provider_process
def fixture_provider(process, provider):
    if not provider_process(process, provider):
        return False
    expected = os.fsencode(Path(__file__).parent / "bin" / provider)
    arguments = hq_conversations.process_arguments(process)
    return arguments is not None and expected in arguments[:2]

hq_conversations.provider_process = fixture_provider
source = Path({str(source)!r})
exec(compile(source.read_bytes(), str(source), "exec"))
""")
    return wrapper
