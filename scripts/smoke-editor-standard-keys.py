#!/usr/bin/env python3
"""Real PTY shortcut scope, saving and input-protocol regression; sibling smoke-editor-interactions.py supplies synthetic fixtures."""
from pathlib import Path
shared=Path(__file__).resolve().with_name('smoke-editor-interactions.py')
source=shared.read_text()
exec(compile(source[:source.index('tests={k:globals()')],str(shared),'exec'))
import shlex
CLOSE=b'\x17'; QUICK=b'\x10'; WORD=b'\x04'; GOTO=b'\x07'; F3=b'\x1bOR'; SF3=b'\x1b[13;2~'
def csi(code,mod):return ('\x1b[%d;%du'%(code,mod)).encode()
@contextlib.contextmanager
def negotiated():
    # Real crossterm capability probe. Only claim CSI-u tests when Forge has explicitly pushed disambiguation.
    old=T.feed
    def extended(self,s):
        check=(getattr(self,'probe_tail','')+s)
        if '\x1b[?u' in check and not getattr(self,'simulated_terminal_replied',False):
            self.simulated_terminal_replied=True
            os.write(self.master,b'\x1b[?1u\x1b[?1;2c')
        self.probe_tail=check[-4:]
        return old(self,s)
    T.feed=extended
    try:yield
    finally:T.feed=old
def isenh(t):
    t.wait(lambda _:'\x1b[>1u' in t.log,'real application must enable keyboard-protocol disambiguation')
def selected(t,p):
    return lambda s:'Discard' in s and 'ALPHA-OPENER' in s
def quick(t,name):
    t.key(QUICK);t.wait(lambda s:'find file' in s.lower() or 'quick open' in s.lower(),'Ctrl+P displays file switcher')
    t.key(name);t.wait(lambda s:name in s.lower(),'query accepted');time.sleep(.18);t.key(b'\r')
def quick_open_typing():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);b=p.parent/'beta.txt'
        quick(t,'beta');t.wait(lambda s:'BETA-OPENER' in s and 'find file' not in s.lower(),'B opens')
        t.key(END);t.paste('!');t.save(b,'BETA-OPENER!\n')
        quick(t,'alpha');t.wait(lambda s:'ALPHA-OPENER=AA' in s,'A undisturbed')
        t.paste('X');t.save(p,'ALPHA-OPENER=AXA\n')
def quick_cancel():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(QUICK);t.wait(lambda s:'find file' in s.lower() or 'quick open' in s.lower(),'Ctrl+P opens')
        t.key('not-in-this-fixture');t.key(ESC);t.paste('X');t.save(p,'ALPHA-OPENER=AXA\n')
def close_active():
    with case('ALPHA-OPENER\n',True) as (t,p):
        b=p.parent/'beta.txt';prepared(t);t.clicktext('beta.txt','side');t.wait(lambda s:'BETA-OPENER' in s,'B opens')
        t.clicktext('BETA-OPENER','body');t.key(END);t.paste('=BB');t.key(CLOSE)
        t.wait(lambda s:'Discard' in s and 'BETA-OPENER=BB' in s and 'Quit ·' not in s,'Ctrl+W closes B only')
        t.key(ESC);t.wait(lambda s:'Discard' not in s and 'BETA-OPENER=BB' in s,'cancel protects B')
        t.key(CLOSE);t.wait(lambda s:'Discard' in s,'second request');t.key('d')
        t.wait(lambda s:'ALPHA-OPENER=AA' in s and 'Discard' not in s,'reveal A upon B discard')
        assert b.read_text()=='BETA-OPENER\n';t.editor_focus();t.save(p,'ALPHA-OPENER=AA\n')
def close_clean_last_workspace():
    with case('ALPHA-OPENER\n',True) as (t,p):
        t.clicktext('alpha.txt','side');t.clicktext('ALPHA-OPENER','body');t.key(CLOSE)
        t.wait(lambda s:'EXPLORER' in s and 'Quit ·' not in s and 'Discard' not in s and 'Exit Forge' not in s,'last tab does not terminate workspace')
        t.clicktext('beta.txt','side');t.wait(lambda s:'BETA-OPENER' in s,'workspace still usable')
def close_clean_neighbor():
    with case('ALPHA-OPENER\n',True) as (t,p):
        b=p.parent/'beta.txt';prepared(t);t.save(p,'ALPHA-OPENER=AA\n')
        t.clicktext('beta.txt','side');t.clicktext('BETA-OPENER','body');t.key(END);t.paste('=BB');t.save(b,'BETA-OPENER=BB\n')
        t.key(CLOSE);t.wait(lambda s:'ALPHA-OPENER=AA' in s and 'Discard' not in s and 'Exit Forge' not in s,'clean B closed, A receives focus')
        assert 'beta.txt' not in t.capture().splitlines()[1][33:]
def close_standalone_clean():
    with case('a\n') as (t,p):
        t.key(CLOSE)
        deadline=time.monotonic()+2.5;st=(0,0)
        while st[0]==0 and time.monotonic()<deadline:
            st=os.waitpid(t.pid,os.WNOHANG);time.sleep(.04)
        assert st[0]==t.pid and os.waitstatus_to_exitcode(st[1])==0,('standalone did not close cleanly',t.capture())
def close_standalone_dirty_cancel():
    with case('a\n') as (t,p):
        t.key(END);t.paste('bc');t.key(CLOSE)
        t.wait(lambda s:'Discard' in s and 'abc' in s,'standalone dirty document confirm')
        t.key(ESC,'d');t.save(p,'abcd\n')
def ansi_tab_fallback():
    old=T.__init__
    def extra(self,root,home,fn):
        (root/'gamma.txt').write_text('GAMMA-OPENER\n');old(self,root,home,fn)
    T.__init__=extra
    try:
      with case('ALPHA-OPENER\n',True) as (t,p):
        for name in ('alpha','beta','gamma'):
            t.clicktext(name+'.txt','side');t.clicktext(name.upper()+'-OPENER','body');t.key(END);t.paste('=draft')
        def which():
            scr=t.capture()
            return next((n for n in ('alpha','beta','gamma') if n.upper()+'-OPENER=draft' in scr),None)
        assert which()=='gamma'
        t.key(b'\x1b[6;5~');a=which();t.key(b'\x1b[6;5~');b=which();t.key(b'\x1b[5;5~');c=which()
        assert None not in (a,b,c) and len({'gamma',a,b})==3 and c==a,(a,b,c)
    finally:T.__init__=old
def quick_cancel_selection_narrow():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(END,SLEFT,SLEFT)
        # Match the physical PTY's new geometry before interpreting ratatui differential output.
        # Otherwise the old 118x34 phantom rows may cause a false positive/negative.
        t.width,t.height=74,20;t.rows=[[' ']*74 for _ in range(20)];t.x=t.y=0
        fcntl.ioctl(t.master,termios.TIOCSWINSZ,struct.pack('HHHH',20,74,0,0))
        t.wait(lambda sc:'F4 Shortcuts' in sc and 'Modified' in sc,'narrow repaint before foreground action')
        t.key(QUICK);t.wait(lambda s:'find file' in s.lower() or 'quick open' in s.lower(),'narrow quick-open')
        t.key(ESC);t.paste('X');t.save(p,'ALPHA-OPENER=X\n')
def word_select():
    with case('foo alpha_beta bar\n') as (t,p):
        t.key(*([RIGHT]*6),WORD);t.paste('Q');t.save(p,'foo Q bar\n')
def raw_backspaces():
    with case('abéc\n') as (t,p):
        t.key(END,b'\x7f',b'\x08');t.save(p,'ab\n')
        assert 'Replace:' not in t.capture()
def find_replace_alias():
    with case('red red\n') as (t,p):
        t.key(FIND);t.paste('red');t.wait(lambda s:'1/2' in s,'Find shows 2 results')
        t.key(ESC,REPLACE);t.wait(lambda s:'Replace:' in s,'Ctrl+R legacy replace')
        t.key(ALL);t.paste('red');t.key(TAB);t.paste('blue');t.key(b'\r',ESC);t.save(p,'blue red\n')
def csi_h_replace():
    with negotiated():
        with case('red red\n') as (t,p):
            isenh(t);t.key(csi(104,5));t.wait(lambda s:'Replace:' in s,'CSI-u Ctrl+H replace')
            t.paste('red');t.key(TAB);t.paste('blue');t.key(b'\r',ESC);t.save(p,'blue red\n')
def f3_open_find():
    with case('prefix red 1 / red 2 / red 3\n') as (t,p):
        t.key(FIND,'red');t.wait(lambda s:'1/3' in s,'first result')
        t.key(F3);t.wait(lambda s:'2/3' in s,'next live match')
        t.key(SF3);t.wait(lambda s:'1/3' in s,'previous live match')
def match_at(keys):
    with case('prefix red1 red2 red3 end\n') as (t,p):
        t.key(FIND,'red');t.wait(lambda s:'1/3' in s,'remember query');t.key(ESC,*keys);t.paste('X');t.key(SAVE)
        t.wait(lambda _:p.read_text()!='prefix red1 red2 red3 end\n','selected match replaced')
        content=p.read_text();test=re.search(r'X([123])',content)
        assert test is not None and content.count('red')==2,repr(content)
        return int(test.group(1))
def f3_after_close():
    first=match_at((F3,));nxt=match_at((F3,F3));prev=match_at((F3,F3,SF3))
    assert nxt==first%3+1 and prev==first,(first,nxt,prev)
def goto_line():
    with case('one\nsecond\nthird\nfour\nfive\n') as (t,p):
        t.key(GOTO);t.wait(lambda s:bool(re.search(r'go to|goto|jump to',s,re.I)), 'Ctrl+G prompt')
        t.key('4',b'\r',HOME);t.paste('!');t.save(p,'one\nsecond\nthird\n!four\nfive\n')
def classic_undo_redo():
    with case('') as (t,p):
        t.paste('a 把');t.key(UNDO);t.save(p,'');t.key(REDO);t.save(p,'a 把')
def enhanced_redo():
    with negotiated():
        with case('') as (t,p):
            isenh(t);t.paste('hello');t.key(UNDO);t.save(p,'');t.key(csi(122,6));t.save(p,'hello')
def legacy_tab():
    with case('a\n') as (t,p):
        t.key(END,TAB);t.save(p,'a   \n')
def enhanced_tabs():
    old=T.__init__
    def extra(self,root,home,fn):
        (root/'gamma.txt').write_text('GAMMA-OPENER\n');old(self,root,home,fn)
    T.__init__=extra
    try:
      with negotiated():
        with case('ALPHA-OPENER\n',True) as (t,p):
            isenh(t)
            for name in ('alpha','beta','gamma'):
                t.clicktext(name+'.txt','side');t.clicktext(name.upper()+'-OPENER','body');t.key(END);t.paste('=draft')
            def which():
                sc=t.capture()
                return next((n for n in ('alpha','beta','gamma') if n.upper()+'-OPENER=draft' in sc),None)
            assert which()=='gamma'
            kb=csi(9,5);reverse=csi(9,6)
            t.key(kb);a=which();t.key(kb);b=which();t.key(reverse);c=which()
            assert a is not None and b is not None and len({'gamma',a,b})==3 and c==a,(a,b,c)
            t.paste('!');t.save(p.parent/(a+'.txt'),a.upper()+'-OPENER=draft!\n')
    finally:T.__init__=old
def active_scope_files_git():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(b'\x1bOQ');t.wait(lambda s:'CHANGES' in s,'Git')
        t.key(CLOSE,b'\x03',WORD);t.wait(lambda s:'CHANGES' in s and 'Discard' not in s and 'Replace:' not in s,'Git keeps own controls')
        t.key(b'\x1bOP');t.wait(lambda s:'EXPLORER' in s,'Files')
        t.key(CLOSE);t.wait(lambda s:'EXPLORER' in s and 'Discard' not in s,'files focus does not close dirty document')
        t.editor_focus();t.save(p,'ALPHA-OPENER=AA\n')
def terminal_raw():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(b'\x1b[19~');t.wait(lambda s:('AGENT SESSIONS' in s and ('sh ' in s or 'Shell' in s)) or '>_' in s,'isolated shell')
        root=p.parent;ready=root/'qa-probe-ready';got=root/'qa-raw-keys'
        send=b'\x03\x17\t\x10\x04\x08\x1bp'
        py=f"import os,termios,tty; old=termios.tcgetattr(0);tty.setraw(0);open({str(ready)!r},'wb').close();data=b''.join(os.read(0,1) for _ in range({len(send)}));open({str(got)!r},'wb').write(data);termios.tcsetattr(0,termios.TCSANOW,old)"
        # Bracketed paste into a normal shell, then execute an isolated local echo probe.
        cmd="python3 -c "+shlex.quote(py);t.key(cmd.encode()+b'\r');t.wait(lambda _:ready.exists(),'fixture shell in raw mode',5)
        t.key(send);t.wait(lambda _:got.exists(),'child PTY received all controls',4)
        assert got.read_bytes()==send,got.read_bytes()
        t.key(b'\x1b[19~');t.wait(lambda s:'EXPLORER' in s and 'ALPHA-OPENER=AA' in s,'draft still intact')
def move_lines():
    with case('one\ntwo\nthree\n') as (t,p):
        t.key(DOWN,b'\x1b[1;3A');t.save(p,'two\none\nthree\n')
        t.key(b'\x1b[1;3B');t.save(p,'one\ntwo\nthree\n')
def help_replace_alias():
    with case('x\n') as (t,p):
        t.key(b'\x1bOS');t.wait(lambda s:'Keyboard shortcuts' in s,'F4 shortcuts')
        t.key('Replace')
        page=t.wait(lambda s:'Replace' in s and ('Ctrl+H' in s or 'Ctrl+h' in s),'replace alias displayed')
        assert bool(re.search(r'Ctrl[+\-][Rr]',page)) and bool(re.search(r'Ctrl[+\-][Hh]',page)),page
        t.key(ESC,END,'!');t.save(p,'x!\n')
def customized_word():
    orig=T.__init__
    def bind(self,root,home,fn):
        folder=home/'forge';folder.mkdir(parents=True,exist_ok=True)
        (folder/'keybindings.conf').write_text('editor_select_word=Alt+b\n')
        orig(self,root,home,fn)
    T.__init__=bind
    try:
      with case('foo alpha beta\n') as (t,p):
        t.key(*([RIGHT]*5),b'\x1bb');t.paste('Q');t.save(p,'foo Q beta\n')
    finally:T.__init__=orig
def clipboard_all():
    with case('original\n') as (t,p):
        t.key(ALL,b'\x03');t.paste('temporary');t.key(ALL,b'\x16');t.save(p,'original\n')
        t.key(ALL,b'\x18');t.save(p,'');t.key(b'\x16');t.save(p,'original\n')

def close_ctrl_f4():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(b'\x1b[1;5S')
        t.wait(lambda sc:'Discard' in sc,'Ctrl+F4 normal xterm F4 with control prompts')
        t.key(ESC);t.wait(lambda sc:'Discard' not in sc,'cancel')
        t.paste('X');t.save(p,'ALPHA-OPENER=AXA\n')
def ctrl_d_must_not_discard():
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(CLOSE);t.wait(lambda sc:'Discard' in sc,'first close prompts')
        t.key(WORD)
        assert 'Discard' in t.capture() and 'ALPHA-OPENER=AA' in t.capture(),t.capture()
        t.key(ESC);t.paste('X');t.save(p,'ALPHA-OPENER=AXA\n')
def ambiguous_f3_is_not_cpr_as_key():
    # Idle find receives a terminal cursor-position report (CPR), not necessarily a keypress.
    with case('prefix red 1 / red 2 / red 3\n') as (t,p):
        t.key(FIND,'red');t.wait(lambda sc:'1/3' in sc,'3 matches')
        t.key(F3);t.wait(lambda sc:'2/3' in sc,'second match')
        t.key(b'\x1b[1;2R')
        assert '2/3' in t.capture(),t.capture()


def alt_p_open_find():
    with case('prefix red1 red2 red3\n') as (t,p):
        t.key(FIND,'red');t.wait(lambda sc:'1/3' in sc,'3 matches')
        t.key(F3);t.wait(lambda sc:'2/3' in sc,'F3 advances')
        t.key(b'\x1bp');t.wait(lambda sc:'1/3' in sc,'Alt+P previous, legacy PTY')
        t.key(b'\x1bp');t.wait(lambda sc:'3/3' in sc,'Alt+P wraps previous')
def alt_p_after_close():
    first=match_at((F3,));prev=match_at((F3,b'\x1bp'))
    assert prev==(first+1)%3+1,(first,prev)
def quick_standalone():
    with case('ALPHA-OPENER\n') as (t,p):
        other=p.parent/'beta.txt';other.write_text('STANDALONE-B\n')
        t.key(END);t.paste('=AA');t.key(LEFT)
        quick(t,'beta');t.wait(lambda sc:'STANDALONE-B' in sc and 'find file' not in sc.lower(),'standalone -> second document')
        t.key(END);t.paste('!');t.save(other,'STANDALONE-B!\n')
        quick(t,'alpha');t.wait(lambda sc:'ALPHA-OPENER=AA' in sc,'original standalone draft restored')
        t.paste('X');t.save(p,'ALPHA-OPENER=AXA\n')

cases={k:globals()[k] for k in 'quick_open_typing quick_cancel close_active close_clean_last_workspace word_select raw_backspaces find_replace_alias csi_h_replace f3_open_find f3_after_close goto_line classic_undo_redo enhanced_redo legacy_tab enhanced_tabs active_scope_files_git terminal_raw move_lines clipboard_all close_clean_neighbor close_standalone_clean close_standalone_dirty_cancel ansi_tab_fallback quick_cancel_selection_narrow help_replace_alias customized_word close_ctrl_f4 ctrl_d_must_not_discard ambiguous_f3_is_not_cpr_as_key alt_p_open_find alt_p_after_close quick_standalone'.split()}
fail={}
for k in args.tests.split(',') if args.tests else cases:
    try:cases[k]();print('PASS',k,flush=True)
    except Exception as e:fail[k]=str(e);print('FAIL',k,repr(str(e)[:350]),flush=True)
print('RESULT '+json.dumps(dict(failed=fail),ensure_ascii=False),flush=True)
sys.exit(int(bool(fail)))
