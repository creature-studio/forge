#!/usr/bin/env python3
"""Real PTY checks for unobscured find matches and non-destructive horizontal wheels."""
from pathlib import Path
src = Path(__file__).with_name('smoke-editor-standard-keys.py')
exec(compile(src.read_text().split('def selected(')[0], str(src), 'exec'))

def resize(t, w, h):
    t.width, t.height = w, h
    t.rows = [[' '] * w for _ in range(h)]
    t.x = t.y = 0
    fcntl.ioctl(t.master, termios.TIOCSWINSZ, struct.pack('HHHH', h, w, 0, 0))

def panel_xy(s):
    for y, row in enumerate(s.splitlines()):
        if '┌ Find in file' in row:
            return row.index('┌ Find in file'), y
    raise AssertionError('missing floating panel')

def visible_hits(standalone, width, replace=False):
    margin = 52 if not standalone else (75 if width > 60 else 16)
    lines = ['Origin', ' '*margin + 'needleALPHA', ' '*margin + 'needleBRAVO',
             'after one', 'after two', 'after three', 'after four']
    text = '\n'.join(lines) + '\n'
    with case(text, not standalone) as (t, p):
        if not standalone:
            t.clicktext('alpha.txt', 'side')
            t.clicktext('Origin', 'body')
            t.key(HOME)
        if width != t.width:
            resize(t, width, 18)
        t.wait(lambda s: 'needleALPHA' in s and 'Origin' in s, 'two lines ready')
        t.key(REPLACE if replace else FIND)
        t.paste('needle')
        first = t.wait(lambda s: '1/2' in s and 'needleALPHA' in s, 'active source hit visible, not just query')
        at = panel_xy(first)
        t.key(F3)
        second = t.wait(lambda s: '2/2' in s and 'needleBRAVO' in s, 'next source hit visible')
        assert at == panel_xy(second), 'navigation moved the controls instead of the source'
        t.key(ESC)
        t.wait(lambda s: 'Origin' in s and '┌ Find in file' not in s, 'Escape restores original view')
        t.paste('!')
        t.save(p, '!' + text)

def left_hit_preserves_context():
    text = 'KEEP origin\nsmallNeedle\ntail\n'
    with case(text) as (t, p):
        t.key(FIND); t.paste('smallNeedle')
        t.wait(lambda s: '1/1' in s and 'KEEP origin' in s and s.count('smallNeedle') == 2,
               'already visible hit left of panel does not jump')
        t.key(ESC)
        assert p.read_text() == text

def wheel(t, code, x, y, times=10):
    # SGR wheel events have a press, no button release.
    os.write(t.master, ('\x1b[<%d;%d;%dM' % (code, x + 1, y + 1)).encode() * times)
    time.sleep(.13)

def horizontal(right, left, inline=False):
    value = 'LEFT|' + ('前' * 64) + '👩\u200d💻|RIGHT-EDGE!\n' + ''.join('scroll-row-%02d\n' % i for i in range(40))
    with case(value, inline) as (t, p):
        if inline:
            t.clicktext('alpha.txt', 'side')  # Tree still owns keyboard; wheel must not steal it.
        sc = t.wait(lambda s: 'LEFT|' in s, 'starting at left edge')
        y, row = next((y, row) for y, row in enumerate(sc.splitlines()) if 'LEFT|' in row)
        x = row.index('LEFT|') + 6
        if not inline:
            t.key(SRIGHT, SRIGHT)
        assert 'RIGHT-EDGE!' not in sc
        wheel(t, right, x, y)
        t.wait(lambda s: 'RIGHT-EDGE!' in s, 'right edge reached without moving down')
        wheel(t, left, x, y)
        t.wait(lambda s: 'LEFT|' in s and 'RIGHT-EDGE!' not in s, 'left edge restored')
        if not inline:
            wheel(t, right, x, y)
            t.wait(lambda s: 'RIGHT-EDGE!' in s, 'resumed horizontal span')
            t.paste('X')
            t.save(p, 'X' + value[2:])
        else:
            assert p.read_text() == value

cases = {
    'wide find': lambda: visible_hits(True, 118),
    'narrow find': lambda: visible_hits(True, 45),
    'narrow replace': lambda: visible_hits(True, 45, True),
    'workspace find': lambda: visible_hits(False, 118),
    'left-side hit': left_hit_preserves_context,
    'native horizontal + selection': lambda: horizontal(67, 66),
    'Shift wheel + selection': lambda: horizontal(69, 68),
    'workspace sidebar focus': lambda: horizontal(67, 66, True),
}
failed = {}
for k, fn in cases.items():
    try:
        fn(); print('PASS', k, flush=True)
    except Exception as e:
        failed[k] = str(e); print('FAIL', k, repr(str(e)[:1600]), flush=True)
print('RESULT', len(cases)-len(failed), '/', len(cases))
sys.exit(bool(failed))
