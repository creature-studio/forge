#!/usr/bin/env python3
"""Real Unix PTY search workflows for Forge; only synthetic local files, no external projects, no user services."""
from pathlib import Path
base=Path(__file__).with_name('smoke-editor-standard-keys.py')
exec(compile(base.read_text().split('def selected(')[0],str(base),'exec'))
import collections
PR=b'\x10'; ALT_C=b'\x1bc'; ALT_W=b'\x1bw'; ALT_R=b'\x1br'
FILES={
 'alpha.txt':'ALPHA-OPENER\n'+''.join('room line %d\n'%n for n in range(2,12))+'THIS-HIT-ZULU\nlast item\n',
 'src/foo/index.rs':'SRC-HEADER\nSRC BEFORE\nSRC HIT FoxtrotDoc at work\nSRC AFTER\n',
 'tests/foo/index.rs':'TEST-HEADER\nTEST BEFORE\nTEST HIT FoxtrotDoc at work\nTEST AFTER\n',
 'src/food/index_more.rs':'FOOD-HEADER\n',
 'src/other/index.rs':'OTHER-HEADER\n',
 'docs/letters.txt':'DOCS-HEADER\nLOWER sentinel echo\nUPPER sentinel ECHO\nTITLE sentinel Echo\nPART sentinel echoing\nREPEAT sentinel echo/ECHO/Echo\nbefore-chinese\n你好 小布谷 你好\n',
 'docs/levels.md':'ACTIVE marker-filters\n','src/levels.rs':'FILTER marker-filters\n',
 'docs/long.txt':'LONG-HEADER\n'+'前'*65+'x'*300+'真实落点'+' z\n',
 'docs/zh note.txt':'中文路径查找\n','index-backup.rs':'INDEX-BACKUP\n',
 'ignoreme/hidden.txt':'IGNORED marker-filters\n','target/skip.txt':'IGNORED marker-filters\n',
 'assets/bin.dat':b'\x00marker-filters\n',
 '.gitignore':'ignoreme/\n','docs/not-a-hit.txt':'no search targets\n',
}
@contextlib.contextmanager
def scene(standalone=False,sizes=False):
    with tempfile.TemporaryDirectory(prefix='forge-search-qa-') as tmp:
        root=Path(tmp)/'repo';root.mkdir();home=Path(tmp)/'home';home.mkdir()
        for k,v in FILES.items():
            p=root/k;p.parent.mkdir(parents=True,exist_ok=True)
            if isinstance(v,bytes):p.write_bytes(v)
            else:p.write_text(v)
        if sizes:
            # Exactly at and above the limit; keep every individual line short.
            for name,n in [('limit.txt',2*1024*1024),('over.txt',2*1024*1024+1)]:
                h=b'BoundedQtx\n';fill=(b'x'*63+b'\n');left=n-len(h)
                (root/name).write_bytes(h+fill*(left//len(fill))+fill[:left%len(fill)])
        subprocess.run(['git','-c','init.defaultBranch=main','init','-q'],cwd=root,check=True,
                       env={'PATH':os.environ['PATH'],'HOME':str(home),'GIT_CONFIG_NOSYSTEM':'1'})
        t=T(root,home,'alpha.txt' if standalone else None)
        try:
            t.wait(lambda s:'\x1b[?2004h' in t.log and (('alpha.txt' in s and 'Shortcuts' in s) if standalone else 'EXPLORER' in s),'isolated Forge ready',9)
            yield t,root
        except Exception:
            if args.dump: print('SCREEN:\n'+t.capture(),flush=True)
            raise
        finally:t.close()
def quick_panel(t):
    t.key(PR);t.wait(lambda sc:'find file' in sc.lower() or 'quick open' in sc.lower(),'Quick Open')
def contents(t,extended=False):
    t.key(csi(102,6) if extended else FIND)
    t.wait(lambda sc:'search contents' in sc.lower() or 'search in files' in sc.lower(),'workspace content search')
def has_panel(sc):return ('search contents' in sc.lower() or 'search in files' in sc.lower() or 'find file' in sc.lower() or 'quick open' in sc.lower())
def text_dump(t,tag):
    time.sleep(.65);sc=t.capture();print('\n##'+tag+'\n'+'\n'.join(x.rstrip() for x in sc.splitlines() if x.strip()),flush=True)
def snap():
    with scene() as (t,p):
        quick_panel(t);t.key('index');text_dump(t,'quick index')
        t.key(ESC);contents(t);t.key('echo');text_dump(t,'workspace echo');t.key(ESC)
    with scene(True) as (t,p):
        t.key(FIND,'a');text_dump(t,'editor find')

def clearq(t):t.key(END,b'\x7f'*90)
def eqcount(t,n,why):
    # Count returned matching LINES (not occurrences). Only accept the state of the result panel.
    return t.wait(lambda s:bool(re.search(r'\b'+str(n)+r'\s+(?:results?|matching lines?)\b',s,re.I)) and not re.search(r'Searching…|Scanning…',s),why,3)
def seekfile(t,name):
    quick_panel(t);clearq(t);t.key(name);t.wait(lambda s:bool(re.search(r'›\s+[^\n]*'+re.escape(name.split('/')[-1]),s,re.I)),'visible file result '+name,3);t.key(b'\r')
def salpha(t,p):
    t.key(END);t.paste('=AA');t.key(LEFT)
def original(p):return FILES['alpha.txt']
def quick_path():
    with scene(True) as (t,p):
        salpha(t,p);quick_panel(t);t.key('tests/foo/index.rs')
        t.wait(lambda s:bool(re.search(r'›\s+tests/foo/index\.rs',s)),'exact relative path',3);t.key(b'\r')
        t.wait(lambda s:'TEST-HEADER' in s and not has_panel(s),'opens chosen duplicate')
        t.key(END);t.paste('!');t.save(p/'tests/foo/index.rs',FILES['tests/foo/index.rs'].replace('TEST-HEADER','TEST-HEADER!'))
        seekfile(t,'alpha.txt');t.wait(lambda s:'ALPHA-OPENER=AA' in s,'return to draft');t.paste('X')
        t.save(p/'alpha.txt',original(p).replace('ALPHA-OPENER','ALPHA-OPENER=AXA'))
def quick_tokens():
    with scene(True) as (t,p):
        quick_panel(t);t.key('tests foo index')
        t.wait(lambda s:bool(re.search(r'›\s+tests/foo/index\.rs',s)),'multi-token directory and filename',3);t.key(b'\r')
        t.wait(lambda s:'TEST-HEADER' in s and not has_panel(s),'opens multi-token match')
def quick_basename():
    with scene() as (t,p):
        quick_panel(t);t.key('index.rs')
        sc=t.wait(lambda s:all(k in s for k in ['src/foo/index.rs','src/other/index.rs','tests/foo/index.rs']),'duplicates show disambiguating parents',3)
        rows=[r for r in sc.splitlines() if re.search(r'›\s+\S*[Ii]ndex',r)]
        assert any(re.search(r'›\s+\S*/index\.rs(?:\s|$)',r) for r in rows),rows
def quick_narrow_esc():
    with scene(True) as (t,p):
        salpha(t,p);t.key(END,SLEFT,SLEFT)
        resize(t,74,24);t.wait(lambda s:'ALPHA-OPENER=AA' in s and ('Modified' in s or 'alpha.txt *' in s),'narrow editor redrawn')
        quick_panel(t);t.key('nowhereinthisrepo');t.wait(lambda s:bool(re.search(r'no (?:results|matching files|matches|files)',s,re.I)),'empty file search',3)
        t.key(ESC);t.paste('X');t.save(p/'alpha.txt',original(p).replace('ALPHA-OPENER','ALPHA-OPENER=X'))
def resize(t,w,h):
    t.width,t.height=w,h;t.rows=[[' ']*w for _ in range(h)];t.x=t.y=0
    fcntl.ioctl(t.master,termios.TIOCSWINSZ,struct.pack('HHHH',h,w,0,0))
def content_nocase():
    with scene() as (t,p):
        contents(t);t.key('echo');eqcount(t,5,'default case-insensitive gives five matching lines')
        sc=t.wait(lambda s:'docs/letters.txt:2:16' in s,'first selected line and match column')
        t.key(DOWN);t.wait(lambda s:'docs/letters.txt:3:16' in s,'next result is uppercase ECHO, not substring')
def content_case_word():
    with scene() as (t,p):
        contents(t);t.key('echo');eqcount(t,5,'insensitive')
        t.key(ALT_C);eqcount(t,3,'match case gives lowercase matches only')
        t.key(ALT_W);eqcount(t,2,'case + whole word rejects echoing')
        t.key(ALT_C);eqcount(t,4,'case insensitive whole word includes UPPER and TITLE')
        t.key(ALT_W);eqcount(t,5,'all flags reversed')
def content_regex_errors():
    with scene() as (t,p):
        contents(t);t.key(ALT_R,r'^(LOWER|UPPER) sentinel ECHO$')
        eqcount(t,2,'regex and case-insensitive semantics')
        t.key(ALT_C);eqcount(t,1,'case-aware regex')
        clearq(t);t.key('(')
        t.wait(lambda s:re.search(r'error|failed|invalid|unclosed',s,re.I),'malformed regex error',3)
        assert has_panel(t.capture())
        clearq(t);t.key('UPPER');eqcount(t,1,'recover from regex error')
def content_chinese():
    with scene() as (t,p):
        contents(t);t.key('小布谷');eqcount(t,1,'Chinese match')
        t.wait(lambda s:'docs/letters.txt:8:4' in s and '你好 小布谷 你好' in s,'Chinese column is character-based')
def content_filter_ignored():
    with scene() as (t,p):
        contents(t);t.key('marker-filters');eqcount(t,2,'only md+rs, not .gitignore/target/binary')
        sc=t.capture();assert not any(x in sc for x in ['ignoreme/hidden.txt:','assets/bin.dat:','target/skip.txt:'])
def content_size_limit():
    with scene(sizes=True) as (t,p):
        contents(t);t.key('BoundedQtx');eqcount(t,1,'only exactly-2-MiB file participates')
        t.wait(lambda s:'limit.txt:1:1' in s and 'over.txt:1' not in s,'correct limit file',5)
def content_extension():
    with scene() as (t,p):
        t.key(b'\x0b');t.wait(lambda s:'command' in s.lower(),'command palette')
        t.key('Filter: extension');t.wait(lambda s:'Filter: extension' in s,'filter command');t.key(b'\r')
        t.wait(lambda s:'Filter extension' in s,'extension prompt');t.key('rs',b'\r')
        sc=t.capture()
        if 'filters' in sc.lower() and ('Esc Back' in sc or 'Esc Close' in sc):t.key(ESC)
        contents(t);t.key('marker-filters');eqcount(t,1,'respects current workspace extension filter')
        t.wait(lambda s:'src/levels.rs:1' in s,'filtered file')
def content_empty_race():
    with scene() as (t,p):
        contents(t);t.key('echo');eqcount(t,5,'original query')
        # Text input must not rely on the original debounce or asynchronous result.
        os.write(t.master,(b'\x7f'*4)+b'quick-nonexistent-zz');t.wait(lambda s:'quick-nonexistent-zz' in s,'edited query')
        t.wait(lambda s:bool(re.search(r'no (?:results|matches)|\b0 results?\b',s,re.I)),'latest no results')
        clearq(t);time.sleep(.37)
        sc=t.capture();assert 'docs/letters.txt:' not in sc and not re.search(r'\b[1-9]\d* results?\b',sc),sc
        t.key('echo',ESC);t.wait(lambda s:not has_panel(s),'cancel')
        quick_panel(t);t.key('index');time.sleep(.65);sc=t.capture()
        assert ('matching files' in sc or 'src/foo/index.rs' in sc) and 'docs/letters.txt:' not in sc
def content_open_from_editor():
    with negotiated():
      with scene(True) as (t,p):
        isenh(t);salpha(t,p);contents(t,True);t.key('FoxtrotDoc');eqcount(t,2,'search workspace from active editor')
        # Walk by the actual preview identity, not filesystem traversal order.
        seen=False
        for _ in range(3):
            sc=t.capture()
            if 'tests/foo/index.rs:3:' in sc:seen=True;break
            t.key(DOWN);time.sleep(.13)
        assert seen,t.capture()
        t.key(b'\r');t.wait(lambda s:'TEST-HEADER' in s and not has_panel(s),'opens chosen content result')
        t.key(HOME);t.paste('!');t.save(p/'tests/foo/index.rs',FILES['tests/foo/index.rs'].replace('TEST HIT','!TEST HIT'))
        seekfile(t,'alpha.txt');t.wait(lambda s:'ALPHA-OPENER=AA' in s,'restore A');t.paste('X')
        t.save(p/'alpha.txt',original(p).replace('ALPHA-OPENER','ALPHA-OPENER=AXA'))
def content_jump_same_document():
    with negotiated():
      with scene(True) as (t,p):
        isenh(t);salpha(t,p);contents(t,True);t.key('THIS-HIT-ZULU');eqcount(t,1,'on-disk match for live editor')
        t.wait(lambda s:'alpha.txt:12:1' in s,'selected line12')
        t.key(b'\r');t.wait(lambda s:not has_panel(s),'dismissed search');t.key(HOME);t.paste('!');t.save(p/'alpha.txt',original(p).replace('ALPHA-OPENER','ALPHA-OPENER=AA').replace('THIS-HIT-ZULU','!THIS-HIT-ZULU'))
def content_narrow_mouse():
    with scene() as (t,p):
        resize(t,74,24);t.wait(lambda s:'EXPLORER' in s,'narrow workspace')
        contents(t);t.key('FoxtrotDoc');eqcount(t,2,'two narrow lines')
        sc=t.capture();rows=sc.splitlines()
        pos=next(((r.index('TEST'),i) for i,r in enumerate(rows) if 'TEST' in r and ('HIT' in r or 'tests/foo' in r)),None)
        assert pos is not None,'target row not visible:\n'+sc
        x,y=pos;t.click(x+1,y);t.wait(lambda s:'tests/foo/index.rs:3:' in s,'clicked row selects right file')
        t.key(b'\r');t.wait(lambda s:'TEST-HEADER' in s and not has_panel(s),'narrow click then Enter opens selected file')
def editor_local_case():
    with scene(True) as (t,p):
        t.key(ALL);t.paste('red RED redPlus RED\n')
        t.key(HOME,FIND);t.paste('red');t.wait(lambda s:bool(re.search(r'\b[1-4]/4\b',s)),'Ctrl+F current buffer finds all four when insensitive',3)
        t.key(ALT_C);t.wait(lambda s:bool(re.search(r'\b[1-2]/2\b',s)),'Ctrl+F case mode',3)
        t.key(ALT_W);t.wait(lambda s:'1/1' in s,'Ctrl+F whole-word',3)
        t.key(ESC);assert (p/'alpha.txt').read_text()==original(p)

def disk_is_unchanged(root):return (root/'alpha.txt').read_text()==FILES['alpha.txt']
def unsaved_visible():
    with negotiated():
      with scene(True) as (t,p):
        isenh(t);t.key(END);t.paste(' UNSAVED-PEARL');t.key(LEFT,LEFT)
        contents(t,True);t.key('UNSAVED-PEARL');eqcount(t,1,'new unsaved hit in workspace')
        t.wait(lambda s:'alpha.txt:1:14' in s and 'UNSAVED-PEARL' in s,'selected draft line + column')
        assert disk_is_unchanged(p);t.key(ESC);t.paste('X');t.save(p/'alpha.txt',FILES['alpha.txt'].replace('ALPHA-OPENER','ALPHA-OPENER UNSAVED-PEAXRL'))
def shadow_disk():
    with negotiated():
      with scene(True) as (t,p):
        isenh(t);t.key(ALL);t.paste('A much shorter unsaved version.\n')
        contents(t,True);t.key('THIS-HIT-ZULU');eqcount(t,0,'dirty live document replaces disk version')
        time.sleep(.45);sc=t.capture();assert 'alpha.txt:12' not in sc and disk_is_unchanged(p),sc
def parked_draft():
    with negotiated():
      with scene(True) as (t,p):
        isenh(t);t.key(END);t.paste(' PARKED-JASPER')
        seekfile(t,'index-backup.rs');t.wait(lambda s:'INDEX-BACKUP' in s and not has_panel(s),'B open')
        t.key(END);t.paste('=BB')
        contents(t,True);t.key('PARKED-JASPER');eqcount(t,1,'parked A draft is searchable')
        t.key(b'\r');t.wait(lambda s:'ALPHA-OPENER PARKED-JASPER' in s and not has_panel(s),'result restores parked A')
        assert disk_is_unchanged(p);t.key(END);t.paste('!');t.save(p/'alpha.txt',FILES['alpha.txt'].replace('ALPHA-OPENER','ALPHA-OPENER PARKED-JASPER!'))
        seekfile(t,'index-backup.rs');t.wait(lambda s:'INDEX-BACKUP=BB' in s and not has_panel(s),'other B draft also intact')
def pinned_empty_priority():
    with scene() as (t,p):
        t.clicktext('index-backup.rs','side');t.clicktext('INDEX-BACKUP','body');t.key(END);t.paste('-pinned')
        seekfile(t,'letters.txt');t.wait(lambda s:'DOCS-HEADER' in s and not has_panel(s),'second pinned doc')
        t.key(END);t.paste('-pinned')
        quick_panel(t);clearq(t);time.sleep(.4)
        sc=t.capture()
        selected=[r for r in sc.splitlines() if re.search(r'›\s+\S+\.(?:txt|rs|md|dat)',r,re.I)]
        assert selected and any(re.search(r'›\s+(?:docs/letters\.txt|index-backup\.rs)\b',r) for r in selected),'selection for empty query: '+repr(selected)
def editor_local_regex_replace():
    with scene(True) as (t,p):
        t.key(ALL);t.paste('a1 a222 end');t.key(HOME,REPLACE);t.paste(r'a\d+');t.key(ALT_R)
        t.wait(lambda s:'1/2' in s or '2/2' in s,'editor regex recognizes variable-length matches')
        t.key(TAB);t.paste('Z');t.key(b'\r',ESC)
        # One current hit is replaced exactly; captures are not assumed.
        t.key(SAVE);t.wait(lambda s:(p/'alpha.txt').read_text() in ('Z a222 end','a1 Z end'),'regex replaces complete matched range')
        t.key(UNDO);t.save(p/'alpha.txt','a1 a222 end')
def regex_error_local():
    with scene(True) as (t,p):
        t.key(FIND);t.paste('(');t.key(ALT_R)
        t.wait(lambda sc:bool(re.search(r'error|invalid|unclosed|failed',sc,re.I)),'editor regex displays invalid input',3)
        t.key(ALL);t.paste('ALPHA');t.wait(lambda sc:'1/1' in sc,'recover local valid regex',3)
        t.key(ESC);assert disk_is_unchanged(p)

def colors(t):
    # Independently reconstruct SGR background cells from what the real PTY wrote.
    # Our ordinary VT snapshot discards color; presence of matching text is not proof of highlighting.
    import unicodedata
    h,w=t.height,t.width;rows=[[' ']*w for _ in range(h)];bg=[[None]*w for _ in range(h)]
    x=y=0;back=None
    token=re.compile(r'\x1b\][^\x07]*(?:\x07|\x1b\\)|\x1b\[[0-?]*[ -/]*[@-~]|\x1b.|.',re.S)
    for m in token.finditer(t.log):
        a=m.group()
        if a.startswith('\x1b['):
            raw=a[2:-1];op=a[-1];pars=[int(q or '0') for q in raw.lstrip('?<=>').replace(':',';').split(';') if (q or '0').isdigit()] or [0];n=pars[0] or 1
            if op in 'Hf':y=min(h-1,n-1);x=min(w-1,(pars[1] if len(pars)>1 and pars[1] else 1)-1)
            elif op=='G':x=min(w-1,n-1)
            elif op=='d':y=min(h-1,n-1)
            elif op=='A':y=max(0,y-n)
            elif op=='B':y=min(h-1,y+n)
            elif op=='C':x=min(w-1,x+n)
            elif op=='D':x=max(0,x-n)
            elif op=='J' and pars[0] in (2,3):rows=[[' ']*w for _ in range(h)];bg=[[None]*w for _ in range(h)]
            elif op=='K':
                lo,hi=(0,x+1) if pars[0]==1 else ((0,w) if pars[0]==2 else (x,w))
                rows[y][lo:hi]=[' ']*(hi-lo);bg[y][lo:hi]=[back]*(hi-lo)
            elif op=='m':
                i=0
                while i<len(pars):
                    v=pars[i];i+=1
                    if v in (0,49):back=None
                    elif v in (38,48,58) and i<len(pars):
                        k=pars[i];i+=1;take=1 if k==5 else (3 if k==2 else 0)
                        val=tuple(pars[i:i+take]);i+=take
                        if v==48:back=(k,val)
                    elif 40<=v<=47 or 100<=v<=107:back=v
            continue
        if a.startswith('\x1b'):continue
        if a=='\r':x=0;continue
        if a=='\n':y=min(h-1,y+1);continue
        if a=='\b':x=max(0,x-1);continue
        cell=0 if unicodedata.combining(a) else (2 if unicodedata.east_asian_width(a) in 'WF' else 1)
        if not unicodedata.category(a).startswith('C') and cell and x<w:
            rows[y][x]=a;bg[y][x]=back
            if cell==2 and x+1<w:rows[y][x+1]='';bg[y][x+1]=back
            x+=cell
    return rows,bg
def compare_preview_highlights():
    with scene() as (t,p):
        contents(t);t.key('echo');eqcount(t,5,'5 matching lines')
        def marks():
            t.wait(lambda s:'REPEAT sentinel echo/ECHO/Echo' in s,'context for all three case variants');t.capture()
            rows,bgs=colors(t)
            for row,styles in zip(rows,bgs):
                # All ASCII on this particular fixture row.
                text=''.join(row);i=text.rfind('REPEAT sentinel echo/ECHO/Echo')
                if i!=-1:
                    k=i+len('REPEAT sentinel ')
                    return [styles[k],styles[k+5],styles[k+10]],styles[k+4]
            raise AssertionError('could not locate ANSI context row')
        values,plain=marks();assert len(set(values))==1 and values[0]!=plain,('insensitive match backgrounds',values,plain)
        t.key(ALT_C);eqcount(t,3,'3 case-sensitive lines');values,plain=marks()
        assert values[0]!=plain and values[1]==plain and values[2]==plain,('case-sensitive highlighting',values,plain)

def quick_windows_paste():
    with scene(True) as (t,p):
        quick_panel(t);t.paste(r'tests\foo\index.rs')
        t.wait(lambda sc:bool(re.search(r'›\s+tests/foo/index\.rs',sc)),'pasted Windows relative path',3)
        t.key(b'\r');t.wait(lambda sc:'TEST-HEADER' in sc and not has_panel(sc),'target file')
def quick_zh_space():
    with scene(True) as (t,p):
        quick_panel(t);t.paste('docs/zh note.txt');t.wait(lambda sc:'› docs/zh note.txt' in sc,'filename with space',3)
        t.key(b'\r');t.wait(lambda sc:'中文路径查找' in sc and not has_panel(sc),'matching UTF-8 file')
def content_context_switches():
    with scene() as (t,p):
        contents(t);t.key('FoxtrotDoc');eqcount(t,2,'two documents')
        for target,header in [('src/foo/index.rs','SRC BEFORE'),('tests/foo/index.rs','TEST BEFORE')]:
            try:sc=t.wait(lambda ss:target+':3' in ss and header in ss,'expected selected document',.55)
            except AssertionError:
                t.key(DOWN);sc=t.wait(lambda ss:target+':3' in ss and header in ss,'preview follows actual selected file',3)
            detail=[r for r in sc.splitlines() if re.search(r'›\s+3\s*│',r)]
            assert detail and (('TEST HIT' if target.startswith('tests/') else 'SRC HIT') in detail[0]),detail
def editor_regex_empty_line():
    with scene(True) as (t,p):
        t.key(ALL);t.paste('one\n\nthree');t.key(UP,UP,HOME,REPLACE)
        t.paste('^$');t.key(ALT_R);t.wait(lambda s:'1/1' in s,'empty-line regex yields one match',3)
        t.key(TAB);t.paste('two');t.key(b'\r',ESC);t.save(p/'alpha.txt','one\ntwo\nthree')

def enter_chinese_byte_column():
    with negotiated():
      with scene(True) as (t,p):
        isenh(t);contents(t,True);t.key('小布谷');eqcount(t,1,'Chinese single result')
        t.wait(lambda s:'docs/letters.txt:8:4' in s,'source column');t.key(b'\r')
        t.wait(lambda s:'letters.txt' in s and '你好 小布谷 你好' in s and not has_panel(s),'editable result at actual visible line 8')
        t.paste('◆');t.save(p/'docs/letters.txt',FILES['docs/letters.txt'].replace('你好 小布谷','你好 ◆小布谷'))
def enter_long_original_column():
    with negotiated():
      with scene(True) as (t,p):
        isenh(t);contents(t,True);t.key('真实落点');eqcount(t,1,'long line single hit')
        t.wait(lambda s:'docs/long.txt:2:366' in s,'original source column, not excerpt offset');t.key(b'\r')
        t.wait(lambda s:'long.txt' in s and not has_panel(s),'open long result')
        t.paste('◆');t.save(p/'docs/long.txt',FILES['docs/long.txt'].replace('真实落点','◆真实落点'))
def query_selection_paste():
    with scene() as (t,p):
        contents(t);t.key('marker-filters');eqcount(t,2,'old results')
        t.key(ALL);t.paste('小布谷');eqcount(t,1,'Ctrl+A and bracketed paste replace old query')
        t.wait(lambda s:'docs/letters.txt:8:4' in s,'new query only')
        t.key(ESC);quick_panel(t);t.key('no-such-filename');t.key(ALL);t.paste(r'tests\foo\index.rs')
        t.wait(lambda sc:bool(re.search(r'›\s+tests/foo/index\.rs',sc)),'filename selected query replaced',3)
def global_escape_selection():
    with negotiated():
      with scene(True) as (t,p):
        isenh(t);salpha(t,p);t.key(END,SLEFT,SLEFT);contents(t,True)
        t.key(ALL);t.paste('小布谷');eqcount(t,1,'global search from selected draft');t.key(ESC);t.paste('X')
        t.save(p/'alpha.txt',original(p).replace('ALPHA-OPENER','ALPHA-OPENER=X'))

def legacy_global_from_editor():
    # Real non-negotiated xterm. Alt+/ is ESC / and must not insert a slash into the file.
    with scene(True) as (t,p):
        salpha(t,p);t.key(b'\x1b/');t.wait(lambda sc:'search contents' in sc.lower() or 'search in files' in sc.lower(),'classic editor global-search fallback')
        t.key('小布谷');eqcount(t,1,'project query before dismiss');t.key(ESC);t.paste('X')
        t.save(p/'alpha.txt',original(p).replace('ALPHA-OPENER','ALPHA-OPENER=AXA'))
def terminal_search_raw():
    # Dedicated synthetic /bin/sh accepts a local raw-mode child; no real terminal/agent or user data.
    import shlex
    with case('ALPHA-OPENER\n',True) as (t,p):
        prepared(t);t.key(b'\x1b[19~');t.wait(lambda sc:'AGENT SESSIONS' in sc or '>_' in sc,'isolated terminal')
        root=p.parent;ready=root/'qastart';got=root/'qakey';send=b'\x1b/\x06\x10'
        child=f"import os,termios,tty;t=termios.tcgetattr(0);tty.setraw(0);open({str(ready)!r},'w').close();b=b''.join(os.read(0,1) for _ in range({len(send)}));open({str(got)!r},'wb').write(b);termios.tcsetattr(0,termios.TCSANOW,t)"
        t.key(('python3 -c '+shlex.quote(child)+'\r').encode());t.wait(lambda sc:ready.exists(),'raw-reader starts',5);t.key(send)
        t.wait(lambda sc:got.exists(),'every byte passed to terminal',4);assert got.read_bytes()==send,repr(got.read_bytes())


def legacy_global_workspace_editor():
    with scene() as (t,p):
        t.clicktext('alpha.txt','side');t.clicktext('ALPHA-OPENER','body');t.key(END);t.paste('=AA');t.key(LEFT)
        t.key(b'\x1b/');t.wait(lambda sc:'search contents' in sc.lower() or 'search in files' in sc.lower(),'classic workspace editor search')
        t.key('FoxtrotDoc');eqcount(t,2,'project-wide, not local');t.key(ESC);t.paste('X')
        t.save(p/'alpha.txt',original(p).replace('ALPHA-OPENER','ALPHA-OPENER=AXA'))


def readonly_find_selected_field():
    with scene(sizes=True) as (t,p):
        over=p/'over.txt'
        with over.open('r+b') as file:file.write(b'Red red RED redstone\n')
        t.clicktext('over.txt','side');t.wait(lambda sc:'Red red RED redstone' in sc,'large read-only preview')
        t.key(TAB,FIND);t.wait(lambda sc:'Find in file' in sc,'local preview search');t.key('red')
        t.wait(lambda sc:bool(re.search(r'\b[1-4]/4\b',sc)),'insensitive read-only matching')
        t.key(ALT_C);t.wait(lambda sc:bool(re.search(r'\b[1-2]/2\b',sc)),'match case');t.key(ALT_W);t.wait(lambda sc:'1/1' in sc,'whole word')
        t.key(ALL);time.sleep(.24);sc=t.capture()
        assert '1/1' in sc,'Ctrl+A must select without dropping current query/results'
        t.paste('redstone');t.wait(lambda sc:'1/1' in sc and any('redstone' in row and 'Red red RED' not in row for row in sc.splitlines()),'paste over selected query')
        t.key(ESC);t.wait(lambda sc:'Find in file' not in sc,'dismiss only read-only find')

checks={k:globals()[k] for k in 'quick_path quick_tokens quick_basename quick_narrow_esc content_nocase content_case_word content_regex_errors content_chinese content_filter_ignored content_size_limit content_extension content_empty_race content_open_from_editor content_jump_same_document content_narrow_mouse editor_local_case unsaved_visible shadow_disk parked_draft pinned_empty_priority editor_local_regex_replace regex_error_local compare_preview_highlights quick_windows_paste quick_zh_space content_context_switches editor_regex_empty_line enter_chinese_byte_column enter_long_original_column query_selection_paste global_escape_selection legacy_global_from_editor terminal_search_raw legacy_global_workspace_editor readonly_find_selected_field'.split()}
fail={}
for name in (args.tests.split(',') if args.tests else checks):
    try:checks[name]();print('PASS',name,flush=True)
    except Exception as exc:fail[name]=str(exc);print('FAIL',name,repr(str(exc)[:225]),flush=True)
print('RESULT '+json.dumps({'failed':fail},ensure_ascii=False),flush=True)
sys.exit(int(bool(fail)))
