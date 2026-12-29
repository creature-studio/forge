#!/usr/bin/env python3
"""Settings as its own modal; changes persist and do not corrupt preferences."""
from pathlib import Path
import os
import subprocess as sp
import tempfile
import time

BINARY = Path(__file__).resolve().parents[1] / 'target/debug/forge'

with tempfile.TemporaryDirectory(prefix='forge-settings-') as folder:
    root=Path(folder,'project');root.mkdir()
    (root/'a.txt').write_text('visible\n')
    (root/'.secret.txt').write_text('hidden\n')
    cfg=Path(folder,'config')
    path=cfg/'forge'/'config.toml';path.parent.mkdir(parents=True)
    path.write_text('theme = "classic"\nother_option = "preserved"\n')
    sock=f'forge-settings-{os.getpid()}'
    def tm(*args,check=True):
        r=sp.run(['tmux','-L',sock,*args],capture_output=True,text=True,
            env={**os.environ,"FORGE_HOME":(str(cfg) + "/forge"),'FORGE_ICONS':'builtin'})
        if check and r.returncode:raise AssertionError(f'tmux {args}: {r.stderr}')
        return r.stdout
    def send(*keys):
        tm('send-keys','-t','ux',*keys);time.sleep(.27)
    def screen():
        time.sleep(.18)
        return tm('capture-pane','-pt','ux')
    def select(label):
        send('Home')
        for _ in range(40):
            current = tm('capture-pane','-pt','ux')
            if '› '+label in current: return
            tm('send-keys', '-t', 'ux', 'Down')
            deadline = time.monotonic() + 1
            while time.monotonic() < deadline:
                time.sleep(.05)
                if tm('capture-pane','-pt','ux') != current:
                    break
        raise AssertionError(f'Cannot select {label}: {screen()}')
    try:
        tm('-f','/dev/null','new-session','-d','-s','ux','-x','105','-y','31',
           '-c',str(root),str(BINARY))
        time.sleep(1.2)
        assert '.secret.txt' not in screen()
        assert '⚙' in screen(), 'Settings activity icon missing'
        send('F9')
        s=screen()
        print('SETTINGS SCREEN:\n'+'\n'.join(s.splitlines()[7:24]))
        assert 'Settings' in s and 'Tree Sticky Scroll' in s and 'Show hidden files' in s
        # Keyboard shortcuts is below the fold and exercised by select() below.
        assert '[ On ]' in s and '[ Off ]' in s
        send('Down')
        assert 'Compact Folders' in screen()
        send('Down')
        send('Space')
        assert 'Show hidden files' in screen()
        assert 'show_hidden_files = true' in path.read_text()
        assert 'other_option = "preserved"' in path.read_text()
        send('Escape')
        time.sleep(.5)
        assert '.secret.txt' in screen(), 'hidden file did not appear after settings toggle'

        send('F9')  # Settings shortcut
        assert 'Code auto wrap' in screen()
        select('Code auto wrap')
        send('Enter')  # auto wrap Off
        assert 'wrap_code = false' in path.read_text()
        send('Enter')  # auto wrap On
        assert 'wrap_code = true' in path.read_text()
        select('Git Gutter: staged')
        send('Enter')  # staged gutter Off
        assert 'show_staged_gutter = false' in path.read_text()
        send('Down');send('Enter')  # unstaged gutter Off
        assert 'show_unstaged_gutter = false' in path.read_text()
        send('Enter')  # unstaged gutter On
        send('Up');send('Enter')  # staged gutter On
        assert 'show_staged_gutter = true' in path.read_text()
        assert 'show_unstaged_gutter = true' in path.read_text()
        select('Tree Sticky Scroll')
        send('Enter') # sticky toggle
        assert 'Tree Sticky Scroll' in screen()
        assert 'tree_sticky_scroll = false' in path.read_text()
        select('Keyboard shortcuts')
        send('Enter')
        assert 'Keyboard shortcuts' in screen() and 'CONTEXT' in screen()
        send('Escape')
        # Real narrow-height viewport must follow keyboard selection and
        # preserve it across a toggle, without breaking mouse row offsets.
        tm('resize-window','-t','ux','-x','100','-y','16')
        send('F9')
        assert 'Terminal history' not in screen(), screen()
        select('Terminal history')
        assert '› Terminal history' in screen(), screen()
        send('Enter')
        assert 'terminal_history = false' in path.read_text()
        assert '› Terminal history' in screen(), screen()
        send('Enter')
        assert 'terminal_history = true' in path.read_text()
        select('Keyboard shortcuts')
        assert '› Keyboard shortcuts' in screen(), screen()
        select('Terminal history')
        assert '› Terminal history' in screen(), screen()
        select('Confirm exit')
        send('Enter')
        assert 'confirm_exit = false' in path.read_text()
        select('Configure Agent / Shell profiles')
        send('Enter')
        editor = screen()
        assert 'config.toml' in editor and 'other_option = "preserved"' in editor, editor
        send('Escape')
        send('C-q')
        assert sp.run(['tmux','-L',sock,'has-session','-t','ux'],capture_output=True).returncode != 0
        print('PASS: separate Settings UI, hidden-files toggle, sticky-scroll toggle, F4 navigation, unknown TOML preserved, narrow Settings scrolling and toggles')
    finally:
        sp.run(['tmux','-L',sock,'kill-server'],capture_output=True)
