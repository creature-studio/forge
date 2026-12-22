#!/usr/bin/env python3
"""Exercise real local find panels and click targets through Forge's three entry points."""
import os
from pathlib import Path
src=Path(__file__).with_name('smoke-search-ux-independent.py')
exec(compile(src.read_text().split('def quick_panel(')[0],str(src),'exec'))

def panel(t,replace=False):
    sc=t.wait(lambda s:'Find in file' in s and ('Replace:' in s if replace else True),'floating local panel')
    lines=sc.splitlines(); ys=[y for y,r in enumerate(lines) if '┌ Find in file' in r]
    assert len(ys)==1,sc
    y=ys[0]; x=lines[y].index('Find in file')
    assert y<min(9,t.height//2) and (t.width<80 or x>t.width//4),(x,y,sc)
    assert not any('Find:' in r or 'Replace:' in r or 'Search text' in r for r in lines[-3:]),sc
    return sc,x,y

def tap(t,label,replace=False):
    sc,x,y=panel(t,replace)
    for row in range(y+1,min(t.height,y+5)):
        i=sc.splitlines()[row].find(label,max(0,x-3))
        if i>=0:
            t.click(i,row);return
    raise AssertionError((label,sc))

def snapshot(t,tag):
    folder=os.getenv('FORGE_CAPTURE_FIND')
    if folder:
        out=Path(folder); out.mkdir(parents=True,exist_ok=True)
        (out/(tag+'.txt')).write_text(t.capture()+'\n')

def interactive(t,tag):
    t.key(FIND);panel(t)
    t.paste('red');t.wait(lambda s:'1/3' in s or '2/3' in s or '3/3' in s,'three matches')
    snapshot(t,tag)
    tap(t,'Aa');t.wait(lambda s:'1/2' in s or '2/2' in s,'real case button')
    tap(t,' W ');t.wait(lambda s:'1/1' in s,'real whole word button')
    tap(t,' W ');tap(t,'Aa');t.wait(lambda s:re.search('[1-3]/3',s),'all three again')
    before=re.search(r'([1-3])/3',t.capture()).group(1)
    tap(t,'↓Next'); t.wait(lambda s:f'{int(before)%3+1}/3' in s,'next on its actual label')
    tap(t,'↑Prev');t.wait(lambda s:f'{before}/3' in s,'previous on its actual label')
    tap(t,'×');t.wait(lambda s:'Find in file' not in s,'close X')

def standalone():
    with case('red RED redstone\nkeep this line\n') as (t,p):
        interactive(t,'standalone-find')
        t.key(REPLACE);panel(t,True);t.key(ALL);t.paste('red')
        # Mouse focuses second field; clicking Replace/All performs actual edit.
        tap(t,'Replacement text',True);t.paste('blue');snapshot(t,'editor-replace')
        sc,x,y=panel(t,True); row=y+3
        start=sc.splitlines()[row].index('Replace');t.click(start+2,row)
        t.wait(lambda s:'1/2' in s or '2/2' in s,'replace button used once')
        tap(t,'All',True);t.wait(lambda s:'0/0' in s,'all remaining matches replaced')
        tap(t,'×',True);t.save(p,'blue blue bluestone\nkeep this line\n')
        t.key(UNDO);t.save(p,'blue RED redstone\nkeep this line\n')
def workspace():
    with case('red RED redstone\n',True) as (t,p):
        t.clicktext('alpha.txt','side');t.clicktext('red RED','body')
        t.key(END);t.paste('!');interactive(t,'workspace-find');t.save(p,'red RED redstone!\n')
def preview():
    with scene(sizes=True) as (t,p):
        size=p/'over.txt'
        with size.open('r+b') as f:f.write(b'Red red RED redstone\n')
        t.clicktext('over.txt','side');t.wait(lambda s:'Red red RED redstone' in s,'preview')
        t.key(TAB,FIND);panel(t);t.paste('red');t.wait(lambda s:bool(re.search(r'[1-4]/4',s)),'four read-only matches')
        snapshot(t,'preview-find')
        before=int(re.search(r'([1-4])/4',t.capture()).group(1))
        t.key(b'\x1bp');t.wait(lambda s:f'{(before-2)%4+1}/4' in s,'Alt+P previous in read-only too')
        t.key(F3);t.wait(lambda s:f'{before}/4' in s,'F3 forward to original hit')
        tap(t,'Aa');t.wait(lambda s:bool(re.search('[12]/2',s)),'preview case')
        tap(t,' W ');t.wait(lambda s:'1/1' in s,'preview word')
        tap(t,'×');t.wait(lambda s:'Find in file' not in s,'preview dismiss')
        with size.open('rb') as f:assert f.read(21)==b'Red red RED redstone\n'
def narrow():
    with case('red\n') as (t,p):
        # Smaller than the full panel, so only short arrow labels can be targets.
        t.width,t.height=33,18;t.rows=[[' ']*33 for _ in range(18)];t.x=t.y=0
        fcntl.ioctl(t.master,termios.TIOCSWINSZ,struct.pack('HHHH',18,33,0,0))
        t.wait(lambda s:'red' in s,'narrow editor repainted')
        t.key(FIND);panel(t)
        t.paste('red');t.wait(lambda s:'1/1' in s,'narrow input')
        sc=t.capture();assert '↑Prev' not in sc and '↓Next' not in sc,sc
        tap(t,'×'); t.wait(lambda s:'Find in file' not in s,'compact close')
        t.key(END);t.paste('!');t.save(p,'red!\n')
def coordinates():
    with case('z\n') as (t,p):
        t.key(FIND);panel(t);t.paste('abcdef')
        sc,x,y=panel(t);r=sc.splitlines()[y+1];at=r.index('abcdef')
        t.click(at+2,y+1);t.paste('X')
        t.wait(lambda s:'abXcdef' in s,'mouse sets query caret, no document click-through')
        t.key(ESC);assert p.read_text()=='z\n'
checks=[standalone,workspace,preview,narrow,coordinates]; fail=[]
for chk in checks:
    try: chk();print('PASS',chk.__name__,flush=True)
    except Exception as e: print('FAIL',chk.__name__,repr(e),flush=True);fail.append(chk.__name__)
print('Real PTY overlay cases',len(checks)-len(fail),'/',len(checks))
raise SystemExit(bool(fail))
