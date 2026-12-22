#!/usr/bin/env python3
"""Independent black-box checks for Forge; requires only Python's stdlib and the checkout's VT decoder.
All input is synthetic; per-case isolated HOME, FORGE_HOME and PTY. Does not start agent sessions."""
import argparse, codecs, contextlib, fcntl, json, os, pty, re, struct, subprocess, sys, tempfile, termios, time
from pathlib import Path
ap=argparse.ArgumentParser()
ap.add_argument('--binary', required=True, type=Path)
ap.add_argument('--checkout', type=Path, default=Path(__file__).resolve().parents[1])
ap.add_argument('--tests',default='',help='comma-separated case names (default: all)')
ap.add_argument('--dump',action='store_true')
args=ap.parse_args()
bin=args.binary.resolve()
assert bin.exists(), bin
codec=args.checkout.resolve()/'scripts/smoke-blame.py'
scope={'__file__':str(codec)}
exec(compile(codec.read_text().split('\nwith tempfile.TemporaryDirectory',1)[0],str(codec),'exec'),scope)
class T(scope['Terminal']):
    def __init__(self, root, home, filename):
        self.width,self.height=118,34
        self.rows=[[' ']*self.width for _ in range(self.height)]
        self.x=self.y=0; self.pending=''
        self.decoder=codecs.getincrementaldecoder('utf-8')('replace')
        self.log=''
        env={'PATH':os.environ.get('PATH','/usr/bin:/bin'), 'USER':'forge-qa', 'HOME':str(home), 'LANG':'C.UTF-8','LC_ALL':'C.UTF-8','TERM':'xterm-256color','SHELL':'/bin/sh','FORGE_HOME':str(home/'forge'),'FORGE_ICONS':'builtin','GIT_CONFIG_NOSYSTEM':'1','XDG_CONFIG_HOME':str(home/'cfg'),'XDG_DATA_HOME':str(home/'data'),'XDG_STATE_HOME':str(home/'state'),'XDG_CACHE_HOME':str(home/'cache'),'XDG_RUNTIME_DIR':str(home/'run'),'DISPLAY':'','WAYLAND_DISPLAY':''}
        (home/'run').mkdir(parents=True,mode=0o700)
        self.pid,self.master=pty.fork()
        if self.pid==0:
            os.chdir(root)
            fcntl.ioctl(1,termios.TIOCSWINSZ,struct.pack('HHHH',self.height,self.width,0,0))
            os.execve(str(bin),[str(bin)]+([str(root/filename)] if filename else []),env)
        fcntl.ioctl(self.master,termios.TIOCSWINSZ,struct.pack('HHHH',self.height,self.width,0,0))
    def feed(self,s):
        self.log=(self.log+s)[-100000:]
        return super().feed(s)
    def key(self,*seq):
        for s in seq:
            if isinstance(s,str): s=s.encode()
            os.write(self.master,s); time.sleep(.045); self.capture()
    def wait(self,cond,label,timeout=5):
        deadline=time.monotonic()+timeout
        while time.monotonic()<deadline:
            screen=self.capture()
            if cond(screen): return screen
            time.sleep(.04)
        scr=self.capture()
        raise AssertionError(label+'; screen:\n'+'\n'.join(x.rstrip() for x in scr.splitlines() if x.strip())[:2200])
    def click(self,x,y):
        for suffix in 'Mm':
            self.key(('\x1b[<0;%d;%d%s'%(x+1,y+1,suffix)).encode())
    def clicktext(self,label,where='all'):
        def positions(scr):
            for i,row in enumerate(scr.splitlines()):
                offset=0 if where!='body' else 30
                end=(30 if where=='side' else len(row))
                p=row.find(label,offset,end)
                if p!=-1 and (where!='side' or i>=2) and (where!='top' or i==0): yield (p,i)
        sc=self.wait(lambda s:bool(list(positions(s))),f'{where} {label}')
        x,y=next(positions(sc));self.click(x+1,y)
    def editor_focus(self):
        # F1 sets visible Files/list focus; Tab moves it to text WITHOUT moving caret or selection.
        self.key(b'\x1bOP',b'\t')
    def paste(self,s):
        self.key(b'\x1b[200~'+s.encode()+b'\x1b[201~')
    def save(self,p,expected):
        self.key(SAVE)
        try:self.wait(lambda s:p.is_file() and p.read_text()==expected,'file content',2)
        except AssertionError:
            got=p.read_text() if p.is_file() else '<not-file>'
            raise AssertionError(f'{p.name}: expected {expected!r}, actual {got!r}; visible: '+' '.join(x.strip() for x in self.capture().splitlines() if any(y in x.lower() for y in ('read-only','changed on disk','unsaved','error','save failed')))[:300])
    def close(self):
        try:super().close()
        except (OSError,ChildProcessError):pass

END=b'\x1b[F';HOME=b'\x1b[H';UP=b'\x1b[A';DOWN=b'\x1b[B';LEFT=b'\x1b[D';RIGHT=b'\x1b[C';SLEFT=b'\x1b[1;2D';SRIGHT=b'\x1b[1;2C';SAVE=b'\x13';BACK=b'\x7f';UNDO=b'\x1a';REDO=b'\x19';FIND=b'\x06';REPLACE=b'\x12';ESC=b'\x1b';DEL=b'\x1b[3~';TAB=b'\t';ALL=b'\x01'
@contextlib.contextmanager
def case(a='',ws=False):
    with tempfile.TemporaryDirectory(prefix='forge-independent-qa-') as d:
        root=Path(d)/'repo';root.mkdir(); home=Path(d)/'home';home.mkdir()
        p=root/'alpha.txt';p.write_text(a)
        if ws:
            (root/'beta.txt').write_text('BETA-OPENER\n')
            # Exercise the Git desktop with a local synthetic repository, no remotes/hooks.
            for cmd in (['init','-q','-b','main'],['add','alpha.txt','beta.txt'],['-c','user.name=Fixture','-c','user.email=sample@example.invalid','-c','core.hooksPath=/dev/null','commit','-qm','fixture']):
                subprocess.run(['git']+cmd,cwd=root,env={'PATH':os.environ['PATH'],'HOME':str(home),'GIT_CONFIG_NOSYSTEM':'1'},check=True,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        t=T(root,home,None if ws else 'alpha.txt')
        try:
            t.wait(lambda s:'\x1b[?2004h' in t.log and ('alpha.txt' in s or (ws and 'EXPLORER' in s)), 'ready',12)
            time.sleep(.2);t.capture()
            if args.dump:print('BOOT:\n'+t.capture(),flush=True)
            yield t,p
        except Exception:
            if args.dump:print('AT FAILURE:\n'+t.capture(),flush=True)
            raise
        finally:t.close()
def save_race():
    with case() as (t,p):
        for i in range(12):
            t.key(b'A');t.key(b'\x13Z')
        t.save(p,'AZ'*12)
def save_paste():
    with case() as (t,p):
        t.key('first');t.key(SAVE+b'\x1b[200~'+'甲乙'.encode()+b'\x1b[201~')
        t.save(p,'first甲乙')
def vertical():
    with case('0123456789\nx\nabcdefghij\n') as (t,p):
        t.key(END,DOWN,DOWN,'X');t.save(p,'0123456789\nx\nabcdefghijX\n')
def grapheme():
    with case('e\u0301\n') as (t,p):
        t.key(END,BACK);t.save(p,'\n');t.key(UNDO);t.save(p,'e\u0301\n')
def zwj():
    with case('X👨‍👩‍👧‍👦Y\n') as (t,p):
        t.key(RIGHT,DEL);t.save(p,'XY\n');t.key(UNDO);t.save(p,'X👨‍👩‍👧‍👦Y\n');t.key(REDO);t.save(p,'XY\n')
def wide():
    with case('中中\nx\nabcd!\n') as (t,p):
        t.key(END,DOWN,DOWN,'+');t.save(p,'中中\nx\nabcd+!\n')
def undo_redo():
    with case() as (t,p):
        t.paste('one\n二🙂');t.key(UNDO);t.save(p,'');t.key(REDO);t.save(p,'one\n二🙂')
def find_replace():
    with case('one needle here\n') as (t,p):
        t.key(REPLACE,'nxedle',HOME,RIGHT,SRIGHT);t.paste('e') # nxedle -> needle
        t.key(TAB);t.paste('Azd');t.key(END,LEFT,SLEFT);t.paste('b') # Azd -> Abd
        t.key(b'\r',ESC);t.save(p,'one Abd here\n')
def find_cancel():
    with case('anchor needle end\n') as (t,p):
        t.key(END,FIND,'needle',ESC,'!');t.save(p,'anchor needle end!\n')
def ext_conflict():
    with case('disk \n') as (t,p):
        t.key(END,'LOCAL');p.write_text('external edit\n');t.key(SAVE);t.wait(lambda s:'changed on disk' in s.lower(),'external conflict')
        assert p.read_text()=='external edit\n'; assert 'LOCAL' in t.capture()
def save_failure():
    with case('base\n') as (t,p):
        t.key(END,'LOCAL'); orig=p.read_bytes();p.unlink();p.mkdir();t.key(SAVE);time.sleep(.3)
        assert p.is_dir() and 'LOCAL' in t.capture(),('lost draft or destroyed directory',t.capture())
        p.rmdir();p.write_bytes(orig);t.save(p,'baseLOCAL\n')
def prepared(t):
    t.clicktext('alpha.txt','side');t.clicktext('ALPHA-OPENER','body');t.key(END);t.paste('=AA');t.key(LEFT)
def stored_cursor(t,p):
    # Return via keyboard without moving the caret.
    t.editor_focus();t.paste('X');t.save(p,'ALPHA-OPENER=AXA\n')
def nav_git():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(b'\x1bOQ') # F2: the real Git accelerator
        t.wait(lambda s:'CHANGES' in s and 'Discard & close' not in s, 'dirty A to Git')
        t.key(b'\x1bOP') # F1: Files
        t.wait(lambda s:'EXPLORER' in s and '=AA' in s,'A restored from Git')
        stored_cursor(t,p)
def nav_agent():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.clicktext('Agent','top')
        t.wait(lambda s:'EXPLORER' not in s and ('AGENT' in s or 'session' in s.lower()) and 'Discard & close' not in s,'empty Agent desktop, no agent started')
        t.clicktext('Files','top')
        t.wait(lambda s:'EXPLORER' in s and '=AA' in s,'A restored from Agent')
        stored_cursor(t,p)
def nav_terminal():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(b'\x1b[19~') # F8, isolated default /bin/sh
        t.wait(lambda s:'Discard & close' not in s and (('AGENT SESSIONS' in s and ('sh ' in s or 'Shell' in s)) or '>_' in s or 'Terminal:' in s),'isolated shell visible')
        # Current Forge uses Agent desktop as its normal local-terminal surface.
        # Toggle its documented F8 again rather than assuming a particular tab dock.
        t.key(b'\x1b[19~')
        t.wait(lambda s:'EXPLORER' in s and 'ALPHA-OPENER=AA' in s,'A restored from F8 terminal')
        stored_cursor(t,p)
def dirty_close_cancel():
    with case('base\n') as (t,p):
        t.key(END);t.paste('DIRTY');t.key(b'\x11')
        t.wait(lambda s:'Discard' in s and ('keep' in s.lower() or 'cancel' in s.lower()), 'Quit dirty must prompt')
        assert p.read_text()=='base\n';t.key(ESC,'!');t.save(p,'baseDIRTY!\n')
def esc_selection():
    with case('base\n') as (t,p):
        t.key(END,ALL,ESC,END,'!');t.save(p,'base\n!')
def scratch():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(b'\x0e')
        t.wait(lambda s:('Untitled' in s or 'untitled' in s) and 'Discard & close' not in s,'new independent scratch')
        t.paste('scratch-marker')
        t.clicktext('alpha.txt','side');t.wait(lambda s:'=AA' in s,'A survives scratch')
        assert p.read_text()=='ALPHA-OPENER\n'
def selection_roundtrip():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(END,SLEFT,SLEFT)
        t.clicktext('beta.txt','side');t.wait(lambda s:'BETA-OPENER' in s,'A to B')
        t.clicktext('alpha.txt','side');t.wait(lambda s:'=AA' in s,'A draft restored')
        t.key(b'\x05');t.paste('X');t.save(p,'ALPHA-OPENER=X\n')
def workspace_unsaved_undo():
    # Verify history by actual on-screen state even when expected saved content equals initial disk.
    with case('ALPHA-OPENER\n',True) as (t,p):
        b=p.parent/'beta.txt'
        prepared(t)
        t.clicktext('beta.txt','side');t.wait(lambda s:'BETA-OPENER' in s and 'Discard & close' not in s,'A -> B')
        t.clicktext('BETA-OPENER','body');t.key(END);t.paste('=BB')
        t.clicktext('alpha.txt','side');t.wait(lambda s:'=AA' in s,'A restored');t.editor_focus();t.key(UNDO)
        t.wait(lambda s:'ALPHA-OPENER' in s and '=AA' not in s,'A undo')
        t.key(REDO);t.save(p,'ALPHA-OPENER=AA\n')
        assert b.read_text()=='BETA-OPENER\n','A Ctrl+S wrote B'
        t.clicktext('beta.txt','side');t.wait(lambda s:'=BB' in s,'B restored');t.editor_focus();t.key(UNDO)
        t.wait(lambda s:'BETA-OPENER' in s and '=BB' not in s,'B undo');t.key(REDO);t.save(b,'BETA-OPENER=BB\n')
def queued_save():
    with case('') as (t,p):
        # There is deliberately NO later save: the last requested revision must reach disk.
        t.key('A');t.key(SAVE+b'B'+SAVE+b'C'+SAVE)
        t.wait(lambda _:p.read_text()=='ABC','third queued save persists last requested revision',2)
def late_edit_dirty():
    with case('') as (t,p):
        t.key('A');t.key(SAVE+b'Z')
        t.wait(lambda _:p.read_text()=='A','saved snapshot A')
        t.key(b'\x11')
        t.wait(lambda s:'Discard' in s and 'Z' in s,'ack must not mark later Z clean or permit silent quit')
        t.key(ESC);t.save(p,'AZ')
def switched_save():
    with case('ALPHA-OPENER\n',True) as (t,p):
        b=p.parent/'beta.txt';prepared(t)
        screen=t.capture(); y,row=next((i,x) for i,x in enumerate(screen.splitlines()) if 0<=x.find('beta.txt')<30)
        x=row.index('beta.txt')+1
        seq=('\x1b[<0;%d;%dM\x1b[<0;%d;%dm'%(x+1,y+1,x+1,y+1)).encode()
        t.key(SAVE+seq)
        t.wait(lambda s:'BETA-OPENER' in s and 'Discard' not in s,'save A+mouse B')
        t.clicktext('BETA-OPENER','body');t.key(END);t.paste('=BB')
        t.wait(lambda s:'=BB' in s and p.read_text()=='ALPHA-OPENER=AA\n','A acknowledgment did not replace B')
        assert b.read_text()=='BETA-OPENER\n';t.save(b,'BETA-OPENER=BB\n')
def scroll_restore():
    text='\n'.join(f'ROW{i:03}' for i in range(200))+'\n'
    with case(text,True) as (t,p):
        t.clicktext('alpha.txt','side');t.clicktext('ROW000','body')
        t.key(END);t.paste('!');t.key(*([b'\x1b[6~']*3))
        def first(scr):
            vals=re.findall(r'ROW(\d{3})',scr);return int(vals[0]) if vals else -1
        prev=first(t.capture()); assert prev>15,('PageDown did not scroll',prev)
        t.clicktext('beta.txt','side');t.wait(lambda s:'BETA-OPENER' in s,'scroll -> B')
        t.clicktext('alpha.txt','side');t.wait(lambda s:first(s)==prev,'restore viewport first-row index: '+str(prev),2)
def click_close_for(t,name):
    def row(scr):
        for i,r in enumerate(scr.splitlines()[:5]):
            x=r.find(name,33)
            if x>=0:
                close=r.find('×',x+len(name))
                if close>=0:return i,close
        return None
    sc=t.wait(lambda s:row(s) is not None,'close tab '+name)
    y,x=row(sc);t.click(x,y)
def close_parked(t,p,save):
    b=p.parent/'beta.txt';prepared(t)
    t.clicktext('beta.txt','side');t.wait(lambda s:'BETA-OPENER' in s,'open B')
    t.clicktext('BETA-OPENER','body');t.key(END);t.paste('=BB')
    click_close_for(t,'alpha.txt')
    t.wait(lambda s:'discard' in s.lower() and 'ALPHA-OPENER=AA' in s,'closing inactive A prompts for A')
    t.key(ESC);t.wait(lambda s:'discard' not in s.lower() and 'ALPHA-OPENER=AA' in s,'cancel preserves A')
    click_close_for(t,'alpha.txt');t.wait(lambda s:'discard' in s.lower(),'A reclose prompt')
    t.key(SAVE if save else 'd');t.wait(lambda s:'discard' not in s.lower() and 'BETA-OPENER=BB' in s,'closing A returns to B')
    assert p.read_text()==('ALPHA-OPENER=AA\n' if save else 'ALPHA-OPENER\n') and b.read_text()=='BETA-OPENER\n'
    t.editor_focus();t.save(b,'BETA-OPENER=BB\n')
def explicit_discard_parked():
    with case('ALPHA-OPENER\n',True) as pair:close_parked(*pair,False)
def explicit_save_parked():
    with case('ALPHA-OPENER\n',True) as pair:close_parked(*pair,True)
def search_restores_user_selection():
    with case('aaZZbb needle\n') as (t,p):
        t.key(RIGHT,RIGHT,SRIGHT,SRIGHT,FIND,ALL);t.paste('needle');t.key(ESC);t.paste('Q');t.save(p,'aaQbb needle\n')
def replace_field_clipboard():
    with case('one red, one blue\n') as (t,p):
        t.key(REPLACE);t.paste('one red');t.key(SLEFT,SLEFT,SLEFT,b'\x03',HOME,ALL);t.paste('one blue')
        t.key(TAB,b'\x16',b'\r',ESC);t.save(p,'one red, red\n')
def clean_redo_after_navigation():
    with case('ALPHA-OPENER\n',True) as (t,p):
        t.clicktext('alpha.txt','side');t.clicktext('ALPHA-OPENER','body');t.key(END);t.paste('A');t.key(UNDO)
        t.clicktext('beta.txt','side');t.wait(lambda s:'BETA-OPENER' in s and 'Discard' not in s,'undone to clean allows navigation')
        t.clicktext('alpha.txt','side');t.wait(lambda s:'ALPHA-OPENER' in s,'clean A reload')
        t.editor_focus();t.key(REDO);t.save(p,'ALPHA-OPENERA\n')
tests={k:globals()[k] for k in 'save_race save_paste vertical grapheme zwj wide undo_redo find_replace find_cancel ext_conflict save_failure dirty_close_cancel esc_selection workspace_unsaved_undo nav_git nav_agent nav_terminal scratch selection_roundtrip queued_save late_edit_dirty switched_save scroll_restore explicit_discard_parked explicit_save_parked search_restores_user_selection replace_field_clipboard clean_redo_after_navigation'.split()}
names=[x for x in args.tests.split(',') if x] or list(tests)
passed=[];failed={}
for n in names:
    try:tests[n]();passed.append(n);print('PASS '+n,flush=True)
    except Exception as e:failed[n]=str(e);print('FAIL '+n+' '+repr(str(e)[:260]),flush=True)
print('RESULT '+json.dumps(dict(passed=passed,failed=failed),ensure_ascii=False),flush=True)
sys.exit(bool(failed))
