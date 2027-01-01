//! A fake T3 Code host command: a `t3` script on the test's `PATH`, ahead
//! of any real one, answering `t3 thread start|send|show` the way the T3
//! server on the developer's computer does. instrukt's shipped `t3`
//! runtime entry drives it unchanged, so the entry's templates are what is
//! under test; a real `t3` is never called.
//!
//! Threads live in a directory of the test: `start` creates `thread:<n>`
//! in the folder it runs in (or a worktree of the requested branch),
//! `send` appends to a thread, and `show` prints a thread's state, as T3's
//! JSON with `--json`, or its latest messages. An unknown thread is "no
//! longer available", as T3 says.
#![allow(
    clippy::unwrap_used,
    reason = "test setup: a failed step fails the test"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::common::TestEnv;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedAttachment {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: usize,
    pub path: PathBuf,
}

const SCRIPT: &str = r###"#!__PYTHON__
import fcntl, hashlib, json, os, pathlib, sqlite3, subprocess, sys, time
from typing import TypedDict
# The state is found from the script's own place, so the text is the same in
# every test: macOS assesses a program it has not seen before it runs it.
root=pathlib.Path(sys.argv[0]).absolute().parent.parent/'t3-state'
root.mkdir(parents=True,exist_ok=True)
args=sys.argv[1:]
with (root/'calls').open('a') as f: f.write(' '.join(args)+'\n')
if args==['--version']:
    print((root/'release').read_text() if (root/'release').exists() else 't3 v0.1.7'); sys.exit(0)
readiness=root.parent/'t3-readiness'
def clock_now():
    import datetime
    value=os.environ.get('INSTRUKT_NOW','')
    if value.startswith('@'):
        try: value=pathlib.Path(value[1:]).read_text().strip()
        except FileNotFoundError: value=''
    if value: return datetime.datetime.fromisoformat(value.replace('Z','+00:00'))
    return datetime.datetime.now(datetime.timezone.utc)
if args[:3]==['auth','session','issue']:
    import base64, datetime, hashlib, time
    # A held issue waits until the test releases it; its pid tells whether
    # the launch is still running or was ended by its caller. A test that
    # failed before releasing it leaves no launch behind: it gives up after a
    # minute. `hold-issue` holds the readiness token's, `hold-every-issue` all.
    label=args[args.index('--label')+1] if '--label' in args else ''
    readiness_issue=label=='instrukt-readiness'
    if ((root/'hold-issue').exists() and readiness_issue) or (root/'hold-every-issue').exists():
        held=root/'held-issues'; held.mkdir(exist_ok=True)
        (held/str(len(list(held.iterdir()))+1)).write_text(str(os.getpid()))
        given_up=time.monotonic()+60
        while not (root/'release-issue').exists():
            if time.monotonic()>given_up: sys.exit(1)
            time.sleep(0.02)
    if (root/'issue-failure').exists() and readiness_issue: print('cannot issue a session',file=sys.stderr); sys.exit(1)
    # The next session number is reserved under the counter's lock, which
    # FakeT3::issued takes too: a late issue takes the next unused number and
    # never writes a lower one. The runner's watch is numbered apart: it takes
    # its session whenever its thread gets there. A runner's stop ends a running
    # issue anywhere, so the counter is replaced whole and never left empty.
    import fcntl
    series,name=('9000','watch-sessions') if label in ('instrukt-run-watch','instrukt-pressure-watch') else ('8000','sessions')
    with open(root/'sessions.lock','a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX)
        counter=root/name; n=int(counter.read_text())+1 if counter.exists() else 1
        temporary=root/(name+'.tmp'); temporary.write_text(str(n)); temporary.replace(counter)
    sid='00000000-0000-4000-%s-%012d'%(series,n)
    ttl=args[args.index('--ttl')+1]
    seconds=int(ttl[:-1])*{'s':1,'m':60,'h':3600}[ttl[-1]]
    scopes=[args[i+1] for i,arg in enumerate(args) if arg=='--scope']; scope=' '.join(scopes)
    claims={'v':1,'kind':'session','sid':sid,'method':'bearer-access-token','scopes':scopes}
    token=base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip('=')+'.test-signature'
    expires=(clock_now()+datetime.timedelta(seconds=seconds)).strftime('%Y-%m-%dT%H:%M:%SZ')
    (readiness/'tokens').mkdir(parents=True,exist_ok=True)
    (readiness/'tokens'/(sid+'.json')).write_text(json.dumps({'digest':hashlib.sha256(token.encode()).hexdigest(),'expires':expires,'revoked':False,'scope':scope,'owner':os.getppid(),'label':label}))
    clock_tmp=readiness/('clock-source.'+str(os.getpid())+'.'+sid+'.tmp')
    clock_tmp.write_text(os.environ.get('INSTRUKT_NOW','')); clock_tmp.replace(readiness/'clock-source')
    print(token); sys.exit(0)
if args[:3]==['auth','session','revoke']:
    import time
    # A held revoke waits until the test releases it: every one while
    # `hold-revoke` is set, the next one once for `hold-next-revoke`, which
    # leaves the runner's watch (series 9000) alone. Its pid
    # tells whether it is still running; it gives up after a minute.
    hold=(root/'hold-revoke').exists()
    if (root/'hold-next-revoke').exists() and '-9000-' not in args[-1]:
        (root/'hold-next-revoke').unlink(missing_ok=True); hold=True
    if hold:
        held=root/'held-revokes'; held.mkdir(exist_ok=True)
        (held/str(len(list(held.iterdir()))+1)).write_text(str(os.getpid()))
        given_up=time.monotonic()+60
        while not (root/'release-revoke').exists():
            if time.monotonic()>given_up: sys.exit(1)
            time.sleep(0.02)
    if (root/'revoke-failure').exists(): sys.exit(1)
    record=readiness/'tokens'/(args[-1]+'.json')
    if record.exists():
        session=json.loads(record.read_text()); session['revoked']=True; record.write_text(json.dumps(session))
    print('Revoked session.'); sys.exit(0)
# T3's project table: a project exists only where a fixture or `project add`
# placed it. Thread commands resolve a path to its deepest containing live
# project; `project add` registers exactly the root it names.
def read_projects():
    table=root/'projects.table'
    return json.loads(table.read_text()) if table.exists() else []
def project_for(checkout):
    path=pathlib.Path(checkout).resolve()
    best=None
    for project in read_projects():
        if project.get('deletedAt') is not None: continue
        workspace=pathlib.Path(project['workspaceRoot'])
        if path==workspace or workspace in path.parents:
            if best is None or len(workspace.parts)>len(pathlib.Path(best['workspaceRoot']).parts): best=project
    return best['id'] if best else None
if args[:2]==['project','add']:
    import fcntl
    rest=args[2:]; title=None; operands=[]
    i=0
    while i<len(rest):
        if rest[i]=='--title': title=rest[i+1]; i+=2
        elif rest[i]=='--': operands.extend(rest[i+1:]); break
        else: operands.append(rest[i]); i+=1
    if len(operands)!=1: sys.exit(2)
    if (root/'down').exists(): print('connect ECONNREFUSED 127.0.0.1:3773',file=sys.stderr); sys.exit(1)
    workspace=str(pathlib.Path(operands[0]).resolve())
    with open(root/'projects.lock','a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX)
        projects=read_projects()
        if any(p['workspaceRoot']==workspace and p.get('deletedAt') is None for p in projects):
            print('Project already exists for workspace root '+workspace+'.',file=sys.stderr); sys.exit(1)
        projects=[p for p in projects if p['workspaceRoot']!=workspace]
        projects.append({'id':'project-'+hashlib.sha256(workspace.encode()).hexdigest(),'workspaceRoot':workspace,'deletedAt':None,'title':title or pathlib.Path(workspace).name})
        temporary=root/('projects.table.'+str(os.getpid())+'.tmp')
        temporary.write_text(json.dumps(projects)); temporary.replace(root/'projects.table')
    print('Added project '+workspace+'.'); sys.exit(0)
if len(args)<2 or args[0]!='thread': sys.exit(2)
command=args[1]; args=args[2:]
flags={}; operands=[]
i=0
while i<len(args):
    if args[i] in ['--title','--worktree','--branch','--project','--messages','--provider','--model']:
        flags[args[i]]=args[i+1]; i+=2
    elif args[i]=='--': operands.extend(args[i+1:]); break
    elif args[i]=='--json': flags['--json']=True; i+=1
    else: operands.append(args[i]); i+=1
if (root/'down').exists() or (command=='list' and (root/'list-failure').exists()):
    print('connect ECONNREFUSED 127.0.0.1:3773',file=sys.stderr); sys.exit(1)
def all_threads():
    return [json.loads(p.read_text()) for p in sorted(root.glob('*.json'))]
# The projection and the thread files change together under this lock: a
# thread's state is projected before its file shows it, as T3 publishes a run
# before its thread reports it, and no projection reads a thread file that a
# concurrent save has yet to project. No hold waits inside it, and a fake
# that cannot take it within `wait_seconds` fails rather than waiting on.
class state_lock:
    wait_seconds: float = 60
    def __enter__(self) -> None:
        self.file=open(root/'state.lock','a')
        given_up=time.monotonic()+self.wait_seconds
        while True:
            try:
                fcntl.flock(self.file,fcntl.LOCK_EX|fcntl.LOCK_NB); return
            except BlockingIOError:
                if time.monotonic()>given_up:
                    self.file.close()
                    print(f'the fake T3 state lock was not released within {self.wait_seconds:g} s',file=sys.stderr); sys.exit(1)
                time.sleep(0.01)
    def __exit__(self,*_: object) -> None: self.file.close()
# What a projection reads of a thread's input and of the thread itself.
class Input(TypedDict, total=False):
    role: str
    text: str
    runId: str | None
    queued: bool
class Thread(TypedDict, total=False):
    threadId: str
    status: str
    activeRunId: str | None
    commandId: str
    settled: bool
    messages: list[Input]
# Projects every thread, `updated` in place of its file when given. Callers
# hold `state_lock`.
def sync_inputs(updated: Thread | None = None) -> None:
    db=pathlib.Path(os.environ['T3CODE_HOME'])/'userdata/statev2.sqlite'
    db.parent.mkdir(parents=True,exist_ok=True)
    with sqlite3.connect(db) as connection:
        connection.execute('CREATE TABLE IF NOT EXISTS projection_projects(project_id TEXT PRIMARY KEY,workspace_root TEXT NOT NULL,deleted_at TEXT)')
        connection.execute('CREATE TABLE IF NOT EXISTS orchestration_command_receipts (command_id TEXT PRIMARY KEY, aggregate_kind TEXT, aggregate_id TEXT, command_type TEXT, status TEXT)')
        connection.execute('CREATE TABLE IF NOT EXISTS orchestration_v2_projection_messages (message_id TEXT PRIMARY KEY,thread_id TEXT,role TEXT,payload_json TEXT)')
        connection.execute('CREATE TABLE IF NOT EXISTS orchestration_v2_projection_runs (run_id TEXT,thread_id TEXT,status TEXT,payload_json TEXT,PRIMARY KEY(thread_id,run_id))')
        connection.execute('CREATE TABLE IF NOT EXISTS orchestration_v2_projection_turn_items(turn_item_id TEXT PRIMARY KEY,thread_id TEXT NOT NULL,ordinal INTEGER NOT NULL DEFAULT 0,type TEXT NOT NULL DEFAULT \'\',status TEXT NOT NULL DEFAULT \'completed\',updated_at TEXT NOT NULL DEFAULT \'\',payload_json TEXT NOT NULL)')
        connection.execute('CREATE TABLE IF NOT EXISTS orchestration_v2_projection_threads(thread_id TEXT PRIMARY KEY,project_id TEXT,title TEXT,created_at TEXT,updated_at TEXT,archived_at TEXT,deleted_at TEXT,payload_json TEXT)')
        def upsert(table, values):
            columns=[row[1] for row in connection.execute('PRAGMA table_info('+table+')') if row[1] in values]
            updates=','.join(column+'=excluded.'+column for column in columns)
            connection.execute('INSERT INTO '+table+' ('+','.join(columns)+') VALUES ('+','.join('?' for _ in columns)+') ON CONFLICT DO UPDATE SET '+updates+' WHERE payload_json!=excluded.payload_json',[values[column] for column in columns])
        # With `lifecycle`, a run is projected as T3 projects it: active while
        # it is the thread's running run, completed once it has ended.
        lifecycle=(root/'lifecycle').exists()
        # finish_turn supplies a separate completed run. This mode removes
        # the fake active projection when the corresponding native turn ends.
        separate_completion=(root/'separate-completion').exists()
        threads=[t for t in all_threads() if not updated or t['threadId']!=updated['threadId']]
        if updated: threads.append(updated)
        for thread in threads:
            if thread.get('projectId') and thread.get('checkout'):
                connection.execute('INSERT OR REPLACE INTO projection_projects(project_id,workspace_root,deleted_at) VALUES(?,?,NULL)',(thread['projectId'],thread['checkout']))
            at=thread.get('updatedAt') or '2026-11-06T10:00:00Z'
            native=dict(thread,id=thread['threadId'],createdAt=thread.get('createdAt',at),updatedAt=at,deletedAt=None)
            native.pop('messages',None);native.pop('checkout',None);native.pop('threadId',None)
            native.setdefault('lineage',{'parentThreadId':None,'relationshipToParent':None})
            connection.execute('INSERT OR IGNORE INTO orchestration_v2_projection_threads VALUES(?,?,?,?,?,NULL,NULL,?)',(thread['threadId'],thread['projectId'],thread['title'],native['createdAt'],at,json.dumps(native)))
            if thread.get('commandId'):
                connection.execute("INSERT OR IGNORE INTO orchestration_command_receipts(command_id,aggregate_kind,aggregate_id,command_type,status) VALUES (?,'thread',?,'thread.create','accepted')",(thread['commandId'],thread['threadId']))
            runs=set()
            for index,message in enumerate(thread['messages']):
                if message['role'] not in ['user','assistant']: continue
                identity=message.get('id') or ('fake:'+thread['threadId']+(':'+'input' if message['role']=='user' else ':assistant')+':'+str(index))
                run=message.get('runId')
                at=message.get('updatedAt') or message.get('createdAt') or '2026-11-06T10:00:00Z'
                payload=dict(message,id=identity,threadId=thread['threadId'],streaming=False,createdAt=at,updatedAt=at)
                upsert('orchestration_v2_projection_messages',dict(message_id=identity,thread_id=thread['threadId'],role=message['role'],run_id=run,node_id=None,streaming=0,created_at=at,updated_at=at,payload_json=json.dumps(payload)))
                if message['role']!='user': continue
                if run and run not in runs:
                    runs.add(run)
                    if separate_completion and (run!=thread.get('activeRunId') or thread['status']=='idle'):
                        connection.execute("DELETE FROM orchestration_v2_projection_runs WHERE thread_id=? AND run_id=?", (thread['threadId'],run))
                        continue
                    queued=message.get('queued',False)
                    entered=not queued and thread['status'] not in ['preparing','queued']
                    status='queued' if queued else (thread['status'] if thread['status'] in ['preparing','queued'] else 'running')
                    completed=None
                    # A settled thread's runs have ended, as T3 settles only then.
                    ended=lifecycle or thread.get('settled')
                    if ended and status=='running' and not (run==thread.get('activeRunId') and thread['status']=='running'):
                        status='completed'; completed=at
                    native={'id':run,'threadId':thread['threadId'],'userMessageId':identity,'status':status,'startedAt':at if entered else None,'requestedAt':at,'completedAt':completed}
                    if lifecycle: native['ordinal']=len(runs)
                    upsert('orchestration_v2_projection_runs',dict(run_id=run,thread_id=thread['threadId'],status=native['status'],requested_at=at,completed_at=completed,payload_json=json.dumps(native)))
        # With `hide-inputs`, a thread whose id the flag file names keeps no
        # input in the projection: its running turn's opening cannot be read.
        hidden=root/'hide-inputs'
        if hidden.exists():
            for thread in hidden.read_text().split():
                connection.execute("DELETE FROM orchestration_v2_projection_messages WHERE thread_id=? AND role='user'",(thread,))
def save(t):
    temporary=root/(t['threadId']+'.'+str(os.getpid())+'.tmp')
    temporary.write_text(json.dumps(t))
    with state_lock():
        sync_inputs(t); temporary.replace(root/(t['threadId']+'.json'))
def find(id):
    file=root/(id+'.json')
    if not file.exists(): print('Thread '+id+' is no longer available.',file=sys.stderr); sys.exit(1)
    return json.loads(file.read_text())
# T3's new-worktree workspace: a worktree of the thread's checkout at
# `folder` from `base`, on the new branch `branch` when one is named, recorded
# on the thread.
def create_worktree(t,folder,base,branch):
    folder.parent.mkdir(exist_ok=True)
    subprocess.run(['git','-C',t['checkout'],'worktree','add','--quiet']+(['-b',branch] if branch is not None else [])+[str(folder),base],check=True)
    t['worktreePath']=str(folder); t['branch']=base if branch is None else branch; t['base']=base
if command=='list':
    # As T3 lists a project's threads: archived ones and delegated subagents are left out.
    threads=[t for t in all_threads() if not t.get('archived') and (t.get('lineage') or {}).get('relationshipToParent')!='subagent']
    if '--project' in flags:
        project=project_for(flags['--project'])
        threads=[t for t in threads if project is not None and (t.get('projectId') or project_for(t['checkout']))==project]
    if (root/'hide-project-id').exists():
        for t in threads: t.pop('projectId',None)
    if (root/'duplicate').exists() and threads:
        copy=dict(threads[0]); copy['threadId']='duplicate'; threads.append(copy)
    print(json.dumps([{k:v for k,v in t.items() if k not in ['messages','checkout','worktreePath','branch']} for t in threads]))
elif command=='start':
    if not (pathlib.Path(os.environ['T3CODE_HOME'])/'userdata/statev2.sqlite').exists():
        with state_lock(): sync_inputs()
    launch=json.loads(os.environ['T3_TEST_LAUNCH']) if 'T3_TEST_LAUNCH' in os.environ else None
    if launch and (root/(launch['threadId']+'.json')).exists(): print(launch['threadId']); sys.exit(0)
    if launch and (root/(launch['threadId']+'.deleted')).exists(): print('Thread not found.',file=sys.stderr); sys.exit(1)
    watch=root/'watch-read-at-start'
    if watch.exists():
        read=readiness/'held-reads'/watch.read_text()
        (root/'read-at-start').write_text(read.read_text() if read.exists() else 'missing')
    while (root/'hold-start').exists():
        (root/'start-held').touch(); time.sleep(0.02)
    if (root/'start-failure').exists(): print('start failed',file=sys.stderr); sys.exit(1)
    n=len(all_threads())+1
    id='s'+str(n)
    while (root/(id+'.json')).exists() or (root/(id+'.deleted')).exists() or (root/(id+'.alias')).exists():
        n+=1
        id='s'+str(n)
    named=root/'next-thread-id'
    if named.exists() and not launch:
        id=named.read_text()
        named.unlink()
        assert not (root/(id+'.json')).exists() and not (root/(id+'.deleted')).exists()
    alias=id
    if launch: id=launch['threadId']
    checkout=str(pathlib.Path(operands[0]).resolve())
    message=sys.stdin.read() if operands[-1]=='-' else operands[-1]
    project=project_for(checkout)
    if project is None: print('No project contains '+checkout+'.',file=sys.stderr); sys.exit(1)
    initial_msg_id=(launch.get('initialMessage',{}).get('messageId') or launch['commandId']) if launch else ('fake:'+id+':input:0')
    claimed_attachments=json.loads(os.environ['T3_TEST_CLAIMED_ATTACHMENTS']) if 'T3_TEST_CLAIMED_ATTACHMENTS' in os.environ else []
    initial_msg={'id':initial_msg_id,'role':'user','text':message,'runId':'run:'+id+':1','requestedAt':'2026-11-06T10:00:00Z','startedAt':'2026-11-06T10:00:00Z','completedAt':None}
    if claimed_attachments: initial_msg['attachments']=claimed_attachments
    t={'runtimeMode':'full-access','interactionMode':'default','threadId':id,'projectId':project,'title':flags.get('--title','Developer thread'),'status':'running','latestRunId':'run:'+id+':1','activeRunId':'run:'+id+':1','updatedAt':'2026-11-06T10:00:00Z','link':'https://example.test/threads/'+id,'providerInstanceId':flags.get('--provider','codex'),'model':flags.get('--model','gpt-test'),'settled':False,'snoozed':False,'pendingRequestCount':0,'archived':False,'worktreePath':None,'branch':None,'checkout':checkout,'messages':[initial_msg]}
    # With `queued-start`, the runtime accepts the thread's opening input
    # and keeps it queued: neither entered nor completed.
    if (root/'queued-start').exists():
        t['status']='queued'; t['messages'][0]['startedAt']=None
    # With `prepare-worktree`, a native launch into a new worktree answers
    # while T3 still prepares it: the thread is `preparing` on the requested
    # branch with no worktree path. T3 prepares on its own schedule, not the
    # observer's: however often the thread is read, the worktree is created
    # and recorded only when T3 finishes (`fixture-finish-preparation`).
    preparing=root/'prepare-worktree'
    if '--worktree' in flags and launch and launch['workspaceStrategy']['type']=='worktree' and preparing.exists():
        t['status']='preparing'; t['messages'][0]['startedAt']=None; t['branch']=flags.get('--branch',flags['--worktree'])
        pending={'folder':str(root/'worktrees'/id),'base':flags['--worktree'],'branch':flags.get('--branch')}
        (root/(launch['threadId']+'.preparing')).write_text(json.dumps(pending)); preparing.unlink()
    elif '--worktree' in flags:
        create_worktree(t,root/'worktrees'/id,flags['--worktree'],flags.get('--branch'))
    if launch:
        t['runtimeMode']=launch['runtimeMode'];t['interactionMode']=launch['interactionMode'];t['createdBy']='user';t['commandId']=launch['commandId']
        # T3 keeps a launch's model selection on its thread as given, options included.
        t['modelSelection']=launch['modelSelection']
        if 'initialMessage' not in launch: t['messages']=[];t['status']='idle';t['latestRunId']=None;t['activeRunId']=None
        if launch['workspaceStrategy']['type']=='existing_worktree':
            t['worktreePath']=launch['workspaceStrategy']['worktreePath'];t['branch']=launch['workspaceStrategy'].get('branch')
        (root/(alias+'.alias')).write_text(id)
        if (root/(alias+'.hold-show')).exists() and not (root/(id+'.hold-show')).exists():
            (root/(id+'.hold-show')).symlink_to(root/(alias+'.hold-show'))
    # Native launch publishes its thread projection before accepting the opening.
    with sqlite3.connect(pathlib.Path(os.environ['T3CODE_HOME'])/'userdata/statev2.sqlite') as db:
        db.execute('CREATE TABLE IF NOT EXISTS projection_projects(project_id TEXT PRIMARY KEY,workspace_root TEXT NOT NULL,deleted_at TEXT)')
        db.execute('INSERT OR REPLACE INTO projection_projects(project_id,workspace_root,deleted_at) VALUES(?,?,NULL)',(t['projectId'],t['checkout']))
        db.execute('CREATE TABLE IF NOT EXISTS orchestration_v2_projection_threads(thread_id TEXT PRIMARY KEY,project_id TEXT,title TEXT,created_at TEXT,updated_at TEXT,archived_at TEXT,deleted_at TEXT,payload_json TEXT)')
        at=t['updatedAt']
        native={'id':id,'projectId':t['projectId'],'title':t['title'],'lineage':{'parentThreadId':None,'relationshipToParent':None},'createdAt':at,'updatedAt':at,'archivedAt':None,'deletedAt':None}
        db.execute('INSERT OR REPLACE INTO orchestration_v2_projection_threads VALUES(?,?,?,?,?,NULL,NULL,?)',(id,t['projectId'],t['title'],at,at,json.dumps(native)))
    save(t)
    if (root/'die-after-start').exists():
        (root/'die-after-start').unlink()
        os.kill(int(os.environ.get('T3_TEST_OPERATION_OWNER',os.getppid())),9)
        sys.exit(1)
    elif not (root/'silent-start').exists(): print(id)
elif command=='send':
    text=sys.stdin.read() if operands[1]=='-' else operands[1]
    held=root/(operands[0]+'.hold-send')
    if held.exists():
        (root/(operands[0]+'.send-held')).write_text(str(os.getpid()))
    while held.exists(): time.sleep(0.02)
    t=find(operands[0])
    ambiguous=root/(operands[0]+'.lose-next-send')
    if ambiguous.exists():
        ambiguous.unlink()
        if (root/(operands[0]+'.hold-lost-response')).exists():
            (root/(operands[0]+'.lost-response-held')).touch()
            while not (root/(operands[0]+'.release-lost-response')).exists(): time.sleep(0.02)
        print('send acknowledgment lost',file=sys.stderr); sys.exit(1)
    # Unlike `lose-next-send`, holds for every send until the test lifts it.
    if (root/(operands[0]+'.lose-sends')).exists(): print('send acknowledgment lost',file=sys.stderr); sys.exit(1)
    if (root/'send-failure').exists(): print('No running T3 Code server uses the fixture store. Start T3 Code, then retry.',file=sys.stderr); sys.exit(1)
    if (root/'send-unreachable').exists():
        print('Could not reach the T3 Code server at http://127.0.0.1:3773. connect ECONNREFUSED 127.0.0.1:3773\nAuthorization: Bearer diagnostic-test-secret\n'+text,file=sys.stderr); sys.exit(1)
    command_id=os.environ.get('T3_TEST_COMMAND_ID')
    rejected_file=root/'rejected-commands'
    if command_id and rejected_file.exists() and command_id in rejected_file.read_text().splitlines():
        print('PREVIOUSLY_REJECTED:'+command_id,file=sys.stderr); sys.exit(3)
    reject=root/(operands[0]+'.reject-next-command')
    if command_id and reject.exists():
        reject.unlink()
        with sqlite3.connect(pathlib.Path(os.environ['T3CODE_HOME'])/'userdata/statev2.sqlite') as db:
            db.execute("INSERT INTO orchestration_command_receipts VALUES (?,'thread',?,'message.dispatch','rejected')", (command_id, operands[0]))
        (root/(operands[0]+'.rejected-input')).write_text(text)
        with rejected_file.open('a') as rf: rf.write(command_id+'\n')
        print('send acknowledgment lost',file=sys.stderr); sys.exit(1)
    hold_submit=root/(operands[0]+'.hold-next-submit')
    held_submit=command_id and hold_submit.exists()
    if held_submit:
        hold_submit.unlink()
        (root/(operands[0]+'.submit-held-input')).write_text(text)
        (root/(operands[0]+'.submit-held')).write_text(command_id)
        while not (root/(operands[0]+'.release-submit')).exists(): time.sleep(0.02)
    if command_id:
        with (root/'dispatch-ids').open('a') as calls: calls.write(command_id+'\n')
        receipts=sqlite3.connect(root/'dispatch-receipts.sqlite')
        receipts.execute('CREATE TABLE IF NOT EXISTS command_receipts (command_id TEXT PRIMARY KEY)')
        receipts.execute('BEGIN IMMEDIATE')
        if receipts.execute('SELECT 1 FROM command_receipts WHERE command_id=?',(command_id,)).fetchone():
            if held_submit: (root/(operands[0]+'.late-deduplicated')).touch()
            sys.exit(0)
        t=find(operands[0])
    t['settled']=False; t['settledAt']=None
    queued=True
    run='run:'+t['threadId']+':'+str(len(t['messages'])+2)
    if t['status'] in ['waiting','idle','completed','stopped','failed','interrupted','cancelled','rolled_back']:
        queued=False; t['latestRunId']=run; t['activeRunId']=run; t['status']='running'
    msg_id=command_id if command_id else ('fake:'+t['threadId']+':input:'+str(len(t['messages'])))
    claimed_attachments=json.loads(os.environ['T3_TEST_CLAIMED_ATTACHMENTS']) if 'T3_TEST_CLAIMED_ATTACHMENTS' in os.environ else []
    msg_entry={'id':msg_id,'role':'user','text':text,'runId':run,'queued':queued,'busy':queued,'requestedAt':'2026-11-06T10:00:00Z','startedAt':None if queued else '2026-11-06T10:00:00Z','completedAt':None}
    if claimed_attachments: msg_entry['attachments']=claimed_attachments
    t['messages'].append(msg_entry)
    save(t)
    if command_id:
        receipts.execute('INSERT INTO command_receipts VALUES (?)',(command_id,))
        receipts.commit()
    if (root/'die-after-send').exists():
        (root/'die-after-send').unlink()
        if command_id:
            os.kill(int((root/'runner-owner').read_text()),9)
        else: os.kill(os.getppid(),9)
    lost_ack=root/(t['threadId']+'.hold-show-after-send')
    if lost_ack.exists():
        lost_ack.unlink()
        (root/(t['threadId']+'.show-held')).unlink(missing_ok=True)
        (root/(t['threadId']+'.hold-show')).touch()
        print('send acknowledgment lost', file=sys.stderr); sys.exit(1)
elif command=='show':
    if (root/'show-failure').exists():
        print('native show unavailable', file=sys.stderr); sys.exit(1)
    held=root/(operands[0]+'.hold-show')
    if held.exists():
        try:
            with (root/(operands[0]+'.show-held')).open('x') as marker:
                marker.write(str(os.getpid()))
        except FileExistsError:
            pass
    while held.exists(): time.sleep(0.02)
    t=find(operands[0]); limit=int(flags.get('--messages',100))
    # A read of a thread T3 still prepares answers it as it is and records
    # that it was seen preparing; it never advances the preparation.
    if (root/(t['threadId']+'.preparing')).exists():
        (root/(t['threadId']+'.read-while-preparing')).touch()
    with state_lock(): sync_inputs()
    if limit==0 and (root/'busy-before-entry').exists():
        counter=root/'entry-checks'; count=int(counter.read_text())+1 if counter.exists() else 1; counter.write_text(str(count))
        if count>=3:
            t['status']='running'; save(t); (root/'busy-before-entry').unlink(); counter.unlink()
    summary={k:v for k,v in t.items() if k not in ['messages','checkout'] and not (k=='projectId' and (root/'hide-project-id').exists())}
    if t['status'] in ['waiting','idle','completed','stopped','failed','interrupted','cancelled','rolled_back']:
        summary['activeRunId']=None
    print(json.dumps({'thread':summary,'messages':[{k:v for k,v in m.items() if k!='queued'} for m in [m for m in t['messages'] if not m.get('queued',False)][-limit:]] if limit else []}))
    if limit==0 and (root/'busy-after-idle-read').exists():
        counter=root/'asap-checks'; count=int(counter.read_text())+1 if counter.exists() else 1; counter.write_text(str(count))
        if count>=2:
            t['status']='running'; save(t); (root/'busy-after-idle-read').unlink(); counter.unlink()
elif command=='fixture-finish-preparation':
    # A fixture control, not a T3 command: T3 finishes preparing the new
    # worktree of a thread launched under `prepare-worktree`, records it on
    # the thread and runs the thread's opening.
    pending_file=root/(operands[0]+'.preparing')
    pending=json.loads(pending_file.read_text())
    t=find(operands[0])
    create_worktree(t,pathlib.Path(pending['folder']),pending['base'],pending['branch'])
    for m in t.get('messages',[]):
        if m.get('role')=='user' and not m.get('queued',False):
            m['startedAt']='2026-11-06T10:00:00Z'
    t['status']='running'; save(t); pending_file.unlink()
else: sys.exit(2)
"###;

/// The fake `t3` of one test.
pub struct FakeT3 {
    script: PathBuf,
    environment: std::collections::BTreeMap<String, String>,
    state: PathBuf,
}

impl FakeT3 {
    pub fn release(&self, value: &str) {
        std::fs::write(self.state_dir().join("release"), value).unwrap();
    }

    pub fn state_dir(&self) -> &std::path::Path {
        &self.state
    }
    pub fn install(env: &mut TestEnv) -> Self {
        Self::create(env)
    }
    pub fn create(env: &TestEnv) -> Self {
        env.readiness_server();
        let bin = env.path("runtime-bin");
        let state = env.path("t3-state");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        let database =
            Path::new(env.injected("T3CODE_HOME").unwrap()).join("userdata/statev2.sqlite");
        if !database.exists() {
            std::fs::create_dir_all(database.parent().unwrap()).unwrap();
            let db = instrukt_core::state_db::rusqlite::Connection::open(database).unwrap();
            db.execute_batch("CREATE TABLE IF NOT EXISTS orchestration_command_receipts(command_id TEXT PRIMARY KEY,aggregate_kind TEXT,aggregate_id TEXT,command_type TEXT,status TEXT);").unwrap();
        }
        let script = bin.join("t3");
        std::fs::write(
            &script,
            // The interpreter is named in full: a test may run instrukt
            // with an empty `PATH`, and T3 still answers.
            SCRIPT.replace(
                "__PYTHON__",
                &crate::common::tool_executable("python3")
                    .display()
                    .to_string(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            script,
            state,
            environment: env.environment().clone(),
        }
    }
    /// The test's root, where T3's project table lives.
    fn root(&self) -> &Path {
        self.state.parent().unwrap()
    }

    /// The live project whose root contains `checkout` most deeply, as T3
    /// resolves a path for `thread start`.
    fn containing_project(&self, checkout: &Path) -> Option<String> {
        let checkout = checkout.canonicalize().unwrap();
        let table: Vec<serde_json::Value> =
            std::fs::read(crate::common::t3_readiness::projects_file(self.root()))
                .ok()
                .map(|bytes| serde_json::from_slice(&bytes).unwrap())
                .unwrap_or_default();
        table
            .iter()
            .filter(|project| project["deletedAt"].is_null())
            .filter(|project| checkout.starts_with(project["workspaceRoot"].as_str().unwrap()))
            .max_by_key(|project| {
                Path::new(project["workspaceRoot"].as_str().unwrap())
                    .components()
                    .count()
            })
            .map(|project| project["id"].as_str().unwrap().to_owned())
    }

    pub fn next_thread_id(&self, id: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        std::fs::write(self.state.join("next-thread-id"), id).unwrap();
    }

    /// Places a live project with id `project` rooted exactly at `checkout`.
    pub fn register_project(&self, checkout: &std::path::Path, project: &str) {
        crate::common::t3_readiness::place_project(self.root(), checkout, project);
    }

    /// Places a live project rooted exactly at `root`, as `t3 project add`
    /// does; its id is the one the fake gives an added project.
    pub fn add_project(&self, root: &Path) {
        crate::common::t3_readiness::place_project(
            self.root(),
            root,
            &crate::common::t3_readiness::default_project_id(root),
        );
    }

    /// The id of the live project containing `checkout` most deeply; the
    /// fixture places one at `checkout` when none does.
    pub fn containing_project_id(&self, checkout: &Path) -> String {
        self.containing_project(checkout).unwrap_or_else(|| {
            self.add_project(checkout);
            crate::common::t3_readiness::default_project_id(checkout)
        })
    }

    /// Thread `id` now belongs to the live project rooted exactly at
    /// `root`, as a thread T3 placed there.
    pub fn place_thread(&self, id: &str, root: &Path) {
        let project = self.project_at(root).unwrap();
        self.change(id, "projectId", project.into());
    }

    /// The id of the live project rooted exactly at `root`, if any.
    pub fn project_at(&self, root: &Path) -> Option<String> {
        let root = root.canonicalize().unwrap();
        let table: Vec<serde_json::Value> =
            std::fs::read(crate::common::t3_readiness::projects_file(self.root()))
                .ok()
                .map(|bytes| serde_json::from_slice(&bytes).unwrap())
                .unwrap_or_default();
        table
            .iter()
            .find(|project| {
                project["deletedAt"].is_null()
                    && Path::new(project["workspaceRoot"].as_str().unwrap()) == root
            })
            .map(|project| project["id"].as_str().unwrap().to_owned())
    }

    pub fn project_id(&self, thread: &str) -> String {
        self.read(thread)["projectId"].as_str().unwrap().into()
    }

    pub fn seed(&self, id: &str, checkout: &std::path::Path, key: &str, brief: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        // A thread belongs to a project: the one containing its checkout,
        // which the fixture places at the checkout when there is none.
        let project = self.containing_project_id(checkout);
        let thread = serde_json::json!({"runtimeMode":"full-access","interactionMode":"default","threadId":id,"projectId":project,"checkout":checkout.to_string_lossy(),"title":key,"status":"running","latestRunId":format!("run:{id}:1"),"activeRunId":format!("run:{id}:1"),"updatedAt":"2026-11-06T10:00:00Z","pendingRequestCount":0,"archived":false,"settled":false,"worktreePath":null,"branch":null,"messages":[{"role":"user","text":brief,"runId":format!("run:{id}:1")}]});
        std::fs::write(
            self.state.join(format!("{id}.fixture")),
            serde_json::to_vec(&thread).unwrap(),
        )
        .unwrap();
        std::fs::rename(
            self.state.join(format!("{id}.fixture")),
            self.state.join(format!("{id}.json")),
        )
        .unwrap();
    }
    /// Projects the threads' current state into T3's store, as the T3 server
    /// does whenever a thread changes.
    pub fn project(&self, env: &TestEnv, id: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        let status = env
            .command(&self.script, env.home())
            .args(["thread", "show", id, "--messages", "1"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }
    /// A person types `text` straight into the thread `id`, as T3's own
    /// interface sends it; with the thread idle it opens a turn of its own.
    pub fn person_sends(&self, env: &TestEnv, id: &str, text: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        let status = env
            .command(&self.script, env.home())
            .args(["thread", "send", id, text])
            .status()
            .unwrap();
        assert!(status.success());
    }
    /// The person at this computer types `text` into thread `id` in T3's own
    /// client: it joins the running turn, and opens one when none runs.
    pub fn types(&self, id: &str, text: &str) {
        self.records(
            id,
            text,
            &serde_json::json!({"createdBy":"user","creationSource":"web"}),
        );
    }
    /// The same while a turn runs whose provider takes no input midway: T3
    /// starts the turn over and names the typed message as its input.
    pub fn types_over(&self, id: &str, text: &str) {
        self.types(id, text);
        let mut t = self.read(id);
        let run = t["activeRunId"].clone();
        let messages = t["messages"].as_array_mut().unwrap();
        let typed = messages.last().unwrap()["id"].clone();
        let opening = messages
            .iter_mut()
            .find(|message| message["role"] == "user" && message["runId"] == run)
            .unwrap();
        opening["startedOverWith"] = typed;
        self.write(id, &t);
    }
    /// T3 records `text` on thread `id` with `author`, the fields it stamps on
    /// a message for whoever sent it.
    pub fn records(&self, id: &str, text: &str, author: &serde_json::Value) {
        let mut t = self.read(id);
        let thread = t["threadId"].as_str().unwrap().to_owned();
        let count = t["messages"].as_array().unwrap().len();
        let joins = t["status"] == "running";
        if !joins {
            let run = serde_json::Value::from(format!("run:{thread}:{}", count + 2));
            t["latestRunId"] = run.clone();
            t["activeRunId"] = run;
            t["status"] = "running".into();
            t["settled"] = false.into();
        }
        let mut message = serde_json::json!({
            "id":format!("fake:{thread}:input:{count}"),"role":"user","text":text,
            "runId":t["activeRunId"],"queued":false,"runStatus":"running",
            "requestedAt":"2026-11-06T10:00:00Z","startedAt":"2026-11-06T10:00:00Z",
            "createdAt":if joins {"2026-11-06T10:00:30Z"} else {"2026-11-06T10:00:00Z"},
        });
        for (field, value) in author.as_object().unwrap() {
            message[field] = value.clone();
        }
        t["messages"].as_array_mut().unwrap().push(message);
        self.write(id, &t);
    }
    /// T3 breaks off thread `id`'s running turn and goes on with its work in
    /// a turn of its own.
    pub fn goes_on(&self, id: &str) {
        let interrupted = self.active_run(id);
        self.set_status(id, "interrupted");
        self.records(
            id,
            "Continue.",
            &serde_json::json!({"createdBy":"system","creationSource":"server","continues":interrupted}),
        );
    }
    pub fn input_log(&self, id: &str) -> String {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "user")
            .map(|m| m["text"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
    pub fn threads(&self) -> Vec<String> {
        let mut ids: Vec<_> = std::fs::read_dir(&self.state)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        ids.sort();
        ids
    }
    /// The runner-owned object binding for the fake native creation receipt.
    pub fn key(&self, id: &str) -> String {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        let thread = self.read(id);
        let command = thread["commandId"].as_str().unwrap_or_default();
        let db = instrukt_core::state_db::rusqlite::Connection::open(
            self.state
                .parent()
                .unwrap()
                .join("home/.instrukt/state/instrukt.db"),
        )
        .unwrap();
        db.query_row(
            "SELECT semantic_key FROM runtime_bindings WHERE start_key=?1",
            [command],
            |row| row.get(0),
        )
        .unwrap()
    }
    /// The provider instance a thread was started on.
    pub fn provider(&self, id: &str) -> instrukt_core::ids::ProviderInstanceId {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        instrukt_core::ids::ProviderInstanceId::parse(
            self.read(id)["providerInstanceId"].as_str().unwrap(),
        )
        .unwrap()
    }
    /// The model a thread was started on.
    pub fn model(&self, id: &str) -> String {
        self.read(id)["model"].as_str().unwrap().to_owned()
    }
    /// The native options a thread was launched with: T3's list of option
    /// `id` and `value`, `null` when its launch sent none.
    pub fn options(&self, id: &str) -> serde_json::Value {
        self.read(id)["modelSelection"]["options"].clone()
    }
    pub fn command_id(&self, id: &str) -> String {
        self.read(id)["commandId"].as_str().unwrap().to_owned()
    }
    pub fn native_id(&self, id: &str) -> String {
        std::fs::read_to_string(self.state.join(format!("{id}.alias")))
            .unwrap_or_else(|_| id.to_owned())
    }
    fn read(&self, id: &str) -> serde_json::Value {
        let id = self.native_id(id);
        serde_json::from_slice(&std::fs::read(self.state.join(format!("{id}.json"))).unwrap())
            .unwrap()
    }
    fn write(&self, id: &str, thread: &serde_json::Value) {
        let id = self.native_id(id);
        let fixture = self.state.join(format!("{id}.fixture"));
        std::fs::write(&fixture, serde_json::to_vec(thread).unwrap()).unwrap();
        std::fs::rename(fixture, self.state.join(format!("{id}.json"))).unwrap();
    }
    pub fn change(&self, id: &str, key: &str, value: serde_json::Value) {
        let mut t = self.read(id);
        t[key] = value;
        self.write(id, &t);
    }
    pub fn flag(&self, name: &str, on: bool) {
        let p = self.state.join(name);
        if on {
            std::fs::write(p, "").unwrap();
        } else if p.exists() {
            std::fs::remove_file(p).unwrap();
        }
    }
    /// The next native launch into a new worktree answers while T3 is still
    /// preparing that worktree. T3 keeps preparing however often the thread
    /// is read, until [`FakeT3::finish_preparation`].
    pub fn prepare_worktree(&self) {
        self.flag("prepare-worktree", true);
    }
    /// Whether thread `id` has been read while T3 was still preparing its
    /// worktree.
    pub fn read_while_preparing(&self, id: &str) -> bool {
        let id = self.native_id(id);
        self.state
            .join(format!("{id}.read-while-preparing"))
            .exists()
    }
    /// T3 finishes preparing thread `id`'s new worktree: it creates the
    /// worktree, records it on the thread and runs the thread's opening.
    pub fn finish_preparation(&self, id: &str) {
        let id = self.native_id(id);
        let status = std::process::Command::new(&self.script)
            .envs(&self.environment)
            .args(["thread", "fixture-finish-preparation", &id])
            .status()
            .unwrap();
        assert!(status.success(), "T3 could not finish preparing {id}");
    }
    /// Whether a start has been held by the `hold-start` flag.
    pub fn start_held(&self) -> bool {
        self.state.join("start-held").exists()
    }
    /// The run thread `id` has active, as the fake records it.
    pub fn active_run(&self, id: &str) -> String {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["activeRunId"].as_str().unwrap().to_owned()
    }
    /// Thread `id`'s inputs leave T3's projection.
    pub fn hide_inputs(&self, id: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        std::fs::write(self.state.join("hide-inputs"), id).unwrap();
    }
    pub fn set_status(&self, id: &str, value: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        let terminal = matches!(
            value,
            "idle"
                | "completed"
                | "stopped"
                | "failed"
                | "interrupted"
                | "cancelled"
                | "rolled_back"
        );
        if terminal {
            self.consume(id);
        }
        let mut t = self.read(id);
        t["status"] = value.into();
        let latest = t["latestRunId"].as_str().map(str::to_owned);
        if terminal {
            t["activeRunId"] = serde_json::Value::Null;
            if let Some(messages) = t["messages"].as_array_mut() {
                for message in messages {
                    if message["role"] == "user" && message["queued"] != true {
                        let already_terminal = matches!(
                            message.get("runStatus").and_then(serde_json::Value::as_str),
                            Some(
                                "completed"
                                    | "failed"
                                    | "interrupted"
                                    | "cancelled"
                                    | "rolled_back"
                            )
                        );
                        if !already_terminal {
                            let run_status = if matches!(
                                value,
                                "failed" | "interrupted" | "cancelled" | "rolled_back"
                            ) && message["runId"].as_str() == latest.as_deref()
                            {
                                value
                            } else {
                                "completed"
                            };
                            message["runStatus"] = run_status.into();
                            if message
                                .get("startedAt")
                                .is_none_or(serde_json::Value::is_null)
                            {
                                message["startedAt"] = "2026-11-06T10:00:00Z".into();
                            }
                            message["completedAt"] = "2026-11-06T10:00:01Z".into();
                        }
                    }
                }
            }
        } else if value == "running"
            && let Some(ref latest_id) = latest
        {
            t["activeRunId"] = latest_id.clone().into();
            if let Some(messages) = t["messages"].as_array_mut() {
                for message in messages {
                    if message["role"] == "user"
                        && message["runId"].as_str() == Some(latest_id.as_str())
                    {
                        message["runStatus"] = "running".into();
                        message["startedAt"] = "2026-11-06T10:00:00Z".into();
                        message["completedAt"] = serde_json::Value::Null;
                    }
                }
            }
        }
        std::fs::write(
            self.state.join(format!("{id}.fixture")),
            serde_json::to_vec(&t).unwrap(),
        )
        .unwrap();
        std::fs::rename(
            self.state.join(format!("{id}.fixture")),
            self.state.join(format!("{id}.json")),
        )
        .unwrap();
    }
    pub fn consume(&self, id: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        let mut t = self.read(id);
        let pending = t["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "user" && m["queued"] == true);
        if pending {
            let mut entered = None;
            for message in t["messages"].as_array_mut().unwrap() {
                if message["role"] == "user" && message["queued"] == true {
                    message["queued"] = false.into();
                    message["runStatus"] = "running".into();
                    message["startedAt"] = "2026-11-06T10:00:00Z".into();
                    message["completedAt"] = serde_json::Value::Null;
                    entered = Some(message["runId"].clone());
                }
            }
            if let Some(run) = entered {
                t["latestRunId"] = run.clone();
                t["activeRunId"] = run;
            }
        }
        std::fs::write(
            self.state.join(format!("{id}.fixture")),
            serde_json::to_vec(&t).unwrap(),
        )
        .unwrap();
        std::fs::rename(
            self.state.join(format!("{id}.fixture")),
            self.state.join(format!("{id}.json")),
        )
        .unwrap();
    }
    pub fn finish(&self, id: &str, status: &str, text: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.set_status(id, status);
        let mut t = self.read(id);
        let run = t["latestRunId"].clone();
        t["messages"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"role":"assistant","text":text,"runId":run}));
        std::fs::write(
            self.state.join(format!("{id}.fixture")),
            serde_json::to_vec(&t).unwrap(),
        )
        .unwrap();
        std::fs::rename(
            self.state.join(format!("{id}.fixture")),
            self.state.join(format!("{id}.json")),
        )
        .unwrap();
    }
    /// The running turn of thread `id` ends on the quota of what it runs on,
    /// which T3 tells its subscribers. `resets_at`: when it says that quota
    /// is available again.
    pub fn run_out(&self, id: &str, resets_at: Option<&str>) {
        let id = self.native_id(id);
        self.set_status(&id, "failed");
        let mut t = self.read(&id);
        let run = t["latestRunId"].clone();
        let selection =
            serde_json::json!({"instanceId":t["providerInstanceId"],"model":t["model"]});
        let input = t["messages"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|message| message["role"] == "user" && message["runId"] == run)
            .unwrap();
        input["selection"] = selection;
        input["quota"] =
            serde_json::json!({"at":input["completedAt"].clone(),"resetsAt":resets_at});
        let fixture = self.state.join(format!("{id}.fixture"));
        std::fs::write(&fixture, serde_json::to_vec(&t).unwrap()).unwrap();
        std::fs::rename(fixture, self.state.join(format!("{id}.json"))).unwrap();
        crate::common::t3_readiness::_quota::announce(&self.state, &id);
    }
    /// Marks thread `id`'s latest run as ended with `status` (`completed`,
    /// `failed`, `interrupted`, etc.) and `completed_at`, and pushes a live
    /// `thread.updated` event over `orchestration.subscribeShell`.
    pub fn finish_turn(&self, id: &str, status: &str, completed_at: &str) {
        let id = self.native_id(id);
        let mut t = self.read(&id);
        let run = t["latestRunId"].clone();
        t["status"] = serde_json::json!(status);
        t["activeRunId"] = serde_json::Value::Null;
        t["updatedAt"] = serde_json::json!(completed_at);
        if let Some(messages) = t["messages"].as_array_mut()
            && let Some(input) = messages
                .iter_mut()
                .find(|message| message["role"] == "user" && message["runId"] == run)
        {
            input["runStatus"] = serde_json::json!(status);
            input["completedAt"] = serde_json::json!(completed_at);
        }
        let fixture = self.state.join(format!("{id}.fixture"));
        std::fs::write(&fixture, serde_json::to_vec(&t).unwrap()).unwrap();
        std::fs::rename(fixture, self.state.join(format!("{id}.json"))).unwrap();
        crate::common::t3_readiness::_quota::announce(&self.state, &id);
    }
    /// Appends a new user run to thread `id` with explicit `run_id`, `status`,
    /// and optional `completed_at`, and pushes `thread.updated` over
    /// `orchestration.subscribeShell`.
    pub fn record_run(
        &self,
        id: &str,
        run_id: &str,
        status: &str,
        started_at: &str,
        completed_at: Option<&str>,
    ) {
        let id = self.native_id(id);
        let mut t = self.read(&id);
        t["status"] = serde_json::json!(status);
        t["latestRunId"] = serde_json::json!(run_id);
        t["activeRunId"] = if completed_at.is_none() {
            serde_json::json!(run_id)
        } else {
            serde_json::Value::Null
        };
        t["updatedAt"] = serde_json::json!(completed_at.unwrap_or(started_at));
        t["messages"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "id": format!("msg:{run_id}"),
                "role": "user",
                "text": "Follow-up prompt.",
                "runId": run_id,
                "queued": false,
                "runStatus": status,
                "requestedAt": started_at,
                "startedAt": started_at,
                "completedAt": completed_at,
            }));
        let fixture = self.state.join(format!("{id}.fixture"));
        std::fs::write(&fixture, serde_json::to_vec(&t).unwrap()).unwrap();
        std::fs::rename(fixture, self.state.join(format!("{id}.json"))).unwrap();
        crate::common::t3_readiness::_quota::announce(&self.state, &id);
    }
    /// Pushes a live `thread.updated` event for thread `id` without changing
    /// its runs (used for metadata-only updates such as renames).
    pub fn announce_change(&self, id: &str) {
        let id = self.native_id(id);
        crate::common::t3_readiness::_quota::announce(&self.state, &id);
    }
    /// The thread's current `latestRunId`.
    pub fn latest_run_id(&self, id: &str) -> String {
        let id = self.native_id(id);
        self.read(&id)["latestRunId"].as_str().unwrap().to_owned()
    }
    /// Whether a subscriber was brought up to date with every thread change.
    pub fn watched(&self) -> bool {
        self.state
            .join(crate::common::t3_readiness::_quota::MARKED)
            .exists()
    }
    /// How many runs thread `id` was given, continuations among them.
    pub fn runs(&self, id: &str) -> usize {
        self.read(&self.native_id(id))["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "user")
            .count()
    }
    /// The continuations the runtime was asked for, in order.
    pub fn continuations(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(self.state.join("continuations"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    pub fn set_pending(&self, id: &str, count: u32) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.change(id, "pendingRequestCount", count.into());
    }
    /// Thread `id` ended its turn and holds only a passive wait (such as a PR
    /// watch): last run completed, `activeRunId` is null, `status` is `waiting`,
    /// `pendingBackgroundTasks` is empty, and `blockedOnThreadWait` is false.
    pub fn park_on_passive_watch(&self, id: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.consume(id);
        let mut t = self.read(id);
        t["status"] = "waiting".into();
        t["activeRunId"] = serde_json::Value::Null;
        t["pendingRequestCount"] = 0.into();
        t["blockedOnThreadWait"] = false.into();
        t["pendingBackgroundTasks"] = serde_json::json!([]);
        if let Some(messages) = t["messages"].as_array_mut() {
            for message in messages {
                if message["role"] == "user" && message["queued"] != true {
                    let already_terminal = matches!(
                        message.get("runStatus").and_then(serde_json::Value::as_str),
                        Some("completed" | "failed" | "interrupted" | "cancelled" | "rolled_back")
                    );
                    if !already_terminal {
                        message["runStatus"] = "completed".into();
                        if message
                            .get("startedAt")
                            .is_none_or(serde_json::Value::is_null)
                        {
                            message["startedAt"] = "2026-11-06T10:00:00Z".into();
                        }
                        message["completedAt"] = "2026-11-06T10:00:01Z".into();
                    }
                }
            }
        }
        std::fs::write(
            self.state.join(format!("{id}.fixture")),
            serde_json::to_vec(&t).unwrap(),
        )
        .unwrap();
        std::fs::rename(
            self.state.join(format!("{id}.fixture")),
            self.state.join(format!("{id}.json")),
        )
        .unwrap();
    }

    /// Thread `id` ended its turn after delegating `worker`, which still
    /// runs: the shape the installed T3 shows for a parent its worker's
    /// background task holds, which waits on no input.
    pub fn park_on_delegate(&self, id: &str, worker: &str) {
        self.change(id, "status", "waiting".into());
        self.change(id, "activeRunId", serde_json::Value::Null);
        self.change(id, "pendingRequestCount", 0.into());
        self.change(id, "blockedOnThreadWait", false.into());
        self.change(
            id,
            "pendingBackgroundTasks",
            serde_json::json!([{
                "taskId": format!("turn-item:delegated-task:{worker}"),
                "kind": "subagent",
                "description": worker,
                "childThreadId": format!("thread:delegated-task:{worker}"),
            }]),
        );
    }
    pub fn delete(&self, id: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        std::fs::rename(
            self.state.join(format!("{id}.json")),
            self.state.join(format!("{id}.deleted")),
        )
        .unwrap();
    }
    /// Brings T3's store to the projection tables the release migrates for
    /// what thread retention reads: runs with their status and times,
    /// runtime requests and delegated tasks with their status. Projections
    /// written from then on fill them.
    pub fn migrate_projection(&self) {
        let db = self.store();
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS projection_projects(project_id TEXT PRIMARY KEY,workspace_root TEXT NOT NULL,deleted_at TEXT);
             CREATE TABLE IF NOT EXISTS orchestration_v2_projection_threads(thread_id TEXT PRIMARY KEY,project_id TEXT,title TEXT,created_at TEXT,updated_at TEXT,archived_at TEXT,deleted_at TEXT,payload_json TEXT);
             CREATE TABLE IF NOT EXISTS orchestration_v2_projection_turn_items(turn_item_id TEXT PRIMARY KEY,thread_id TEXT NOT NULL,ordinal INTEGER NOT NULL DEFAULT 0,type TEXT NOT NULL DEFAULT '',status TEXT NOT NULL DEFAULT 'completed',updated_at TEXT NOT NULL DEFAULT '',payload_json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS orchestration_v2_projection_messages(message_id TEXT PRIMARY KEY,thread_id TEXT,role TEXT,payload_json TEXT);
             CREATE TABLE IF NOT EXISTS orchestration_v2_projection_runs(run_id TEXT,thread_id TEXT,status TEXT,payload_json TEXT,PRIMARY KEY(thread_id,run_id));
             CREATE TABLE IF NOT EXISTS orchestration_v2_projection_runtime_requests(runtime_request_id TEXT PRIMARY KEY,thread_id TEXT NOT NULL,status TEXT NOT NULL,payload_json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS orchestration_v2_projection_subagents(subagent_id TEXT PRIMARY KEY,thread_id TEXT,child_thread_id TEXT,status TEXT,updated_at TEXT,payload_json TEXT);
             CREATE TABLE IF NOT EXISTS orchestration_v2_projection_context_transfers(context_transfer_id TEXT PRIMARY KEY,source_thread_id TEXT,target_thread_id TEXT,type TEXT,status TEXT,payload_json TEXT);
             CREATE TABLE IF NOT EXISTS orchestration_events(sequence INTEGER PRIMARY KEY,application_event_version INTEGER,aggregate_kind TEXT,stream_id TEXT,event_type TEXT,payload_json TEXT,command_id TEXT);
             CREATE TABLE IF NOT EXISTS orchestration_v2_effect_outbox(effect_id TEXT PRIMARY KEY,thread_id TEXT,effect_type TEXT,status TEXT,payload_json TEXT);",
        )
        .unwrap();
        for table in [
            "orchestration_v2_turn_item_positions",
            "orchestration_v2_projection_nodes",
            "orchestration_v2_projection_context_handoffs",
            "orchestration_v2_projection_plans",
            "mcp_app_model_context",
            "projection_thread_messages",
        ] {
            db.execute_batch(&format!(
                "CREATE TABLE IF NOT EXISTS {table}(thread_id TEXT,payload_json TEXT)"
            ))
            .unwrap();
        }
        for column in ["origin", "completion_delivery_state"] {
            let exists: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('orchestration_v2_projection_subagents') WHERE name=?1)",
                [column], |row| row.get(0),
            ).unwrap();
            if !exists {
                db.execute_batch(&format!(
                    "ALTER TABLE orchestration_v2_projection_subagents ADD COLUMN {column} TEXT"
                ))
                .unwrap();
            }
        }
        let messages = db
            .prepare("SELECT name FROM pragma_table_info('orchestration_v2_projection_messages')")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for (column, kind) in [
            ("streaming", "INTEGER"),
            ("created_at", "TEXT"),
            ("updated_at", "TEXT"),
        ] {
            if !messages.iter().any(|found| found == column) {
                db.execute_batch(&format!(
                    "ALTER TABLE orchestration_v2_projection_messages ADD COLUMN {column} {kind}"
                ))
                .unwrap();
            }
        }
        let columns: Vec<String> = db
            .prepare("SELECT name FROM pragma_table_info('orchestration_v2_projection_runs')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for column in ["status", "requested_at", "completed_at"] {
            if !columns.iter().any(|found| found == column) {
                db.execute_batch(&format!(
                    "ALTER TABLE orchestration_v2_projection_runs ADD COLUMN {column} TEXT"
                ))
                .unwrap();
            }
        }
    }
    /// T3's store, as the fake's server writes it.
    /// Native tombstones, receipts and outbox work at the runtime boundary.
    pub fn retention_cleanup(&self, count: usize, cleanup: instrukt_runtime::purge::Cleanup) {
        use instrukt_runtime::purge::{Cleanup, PurgeCommandId};
        let db = self.store();
        let offset = match cleanup {
            Cleanup::InProgress => 0,
            Cleanup::Held => 1000,
            Cleanup::Failed => 2000,
            Cleanup::Completed => 3000,
        };
        for index in 0..count {
            let id = format!("fixture-cleanup-{}", offset + index);
            let command = format!(
                "{}{:064x}",
                PurgeCommandId::RETENTION_PREFIX,
                offset + index
            );
            let payload = serde_json::json!({"id":id,"title":"retained content","deletedAt":"2026-01-01T00:00:00Z"}).to_string();
            db.execute("INSERT INTO orchestration_v2_projection_threads(thread_id,title,updated_at,deleted_at,payload_json) VALUES(?1,'retained content','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z',?2)", [&id,&payload]).unwrap();
            db.execute("INSERT INTO orchestration_command_receipts VALUES(?1,'thread',?2,'thread.delete','accepted')", [&command,&id]).unwrap();
            db.execute("INSERT INTO orchestration_events(application_event_version,aggregate_kind,stream_id,event_type,payload_json,command_id) VALUES(2,'thread',?1,'thread.deleted',?2,?3)", [&id,&payload,&command]).unwrap();
            let effect = match cleanup {
                Cleanup::InProgress => Some("running"),
                Cleanup::Failed => Some("failed"),
                _ => None,
            };
            if let Some(status) = effect {
                db.execute("INSERT INTO orchestration_v2_effect_outbox(effect_id,thread_id,effect_type,status,payload_json) VALUES(?1,?1,'thread-content.purge',?2,'{}')", [&id,status]).unwrap();
            }
        }
    }
    pub fn clear_retention_cleanup(&self) {
        let db = self.store();
        db.execute_batch("DELETE FROM orchestration_events WHERE stream_id LIKE 'fixture-cleanup-%'; DELETE FROM orchestration_v2_effect_outbox WHERE thread_id LIKE 'fixture-cleanup-%'; DELETE FROM orchestration_command_receipts WHERE aggregate_id LIKE 'fixture-cleanup-%'; DELETE FROM orchestration_v2_projection_threads WHERE thread_id LIKE 'fixture-cleanup-%';").unwrap();
    }

    fn store(&self) -> instrukt_core::state_db::rusqlite::Connection {
        instrukt_core::state_db::rusqlite::Connection::open(
            Path::new(&self.environment["T3CODE_HOME"]).join("userdata/statev2.sqlite"),
        )
        .unwrap()
    }
    /// Edits thread `id`'s projection row with `json_set` arguments `edits`.
    fn project_payload(
        &self,
        id: &str,
        edits: &str,
        value: &dyn instrukt_core::state_db::rusqlite::ToSql,
    ) {
        let changed = self
            .store()
            .execute(
                &format!(
                    "UPDATE orchestration_v2_projection_threads SET payload_json=json_set(payload_json,{edits}) WHERE thread_id=?1"
                ),
                instrukt_core::state_db::rusqlite::params![id, value],
            )
            .unwrap();
        assert_eq!(changed, 1, "thread {id} has a projection row");
    }
    /// Thread `id`'s turn ends and it settles at `at`, as T3's `thread.settle`
    /// leaves it: idle, settled with its settling time, its runs projected
    /// ended. The settling is its latest update.
    pub fn settle_at(&self, id: &str, at: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.set_status(id, "idle");
        self.change(id, "activeRunId", serde_json::Value::Null);
        self.change(id, "settled", true.into());
        self.change(id, "settledAt", at.into());
        self.change(id, "updatedAt", at.into());
        let status = std::process::Command::new(&self.script)
            .envs(&self.environment)
            .args(["thread", "show", id, "--messages", "1"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        self.store()
            .execute(
                "UPDATE orchestration_v2_projection_threads SET updated_at=?2 WHERE thread_id=?1",
                [id, at],
            )
            .unwrap();
        self.project_payload(
            id,
            "'$.settledOverride','settled','$.settledAt',?2,'$.updatedAt',?2",
            &at,
        );
    }
    /// Structured human provenance and a correlated finished reply, projected
    /// by the same fake producer as native sends and thread reads.
    pub fn human_dialogue_at(&self, id: &str, question: &str, answer: &str, at: &str) {
        let id = self.native_id(id);
        let thread = self.read(&id);
        let input = thread["messages"]
            .as_array()
            .and_then(|messages| messages.first())
            .and_then(|message| message["id"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("fake:{id}:input:0"));
        let run = thread["latestRunId"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("human-run:{id}"));
        self.change(&id,"messages",serde_json::json!([
            {"id":input,"role":"user","text":question,"runId":run,"createdBy":"user","creationSource":"web","createdAt":at,"updatedAt":at},
            {"id":format!("human-reply:{id}"),"role":"assistant","text":answer,"runId":run,"createdBy":"agent","creationSource":"provider","createdAt":at,"updatedAt":at}
        ]));
        self.change(&id, "createdAt", at.into());
        self.settle_at(&id, at);
        self.store().execute("UPDATE orchestration_v2_projection_threads SET created_at=?2,payload_json=json_set(payload_json,'$.createdAt',?2) WHERE thread_id=?1",[id.as_str(),at]).unwrap();
    }
    /// A person pins thread `id` at `at`.
    pub fn pin_at(&self, id: &str, at: &str) {
        let resolved = self.native_id(id);
        self.project_payload(&resolved, "'$.pinnedAt',?2", &at);
    }
    /// A person opens thread `id` at `at`, as T3 records the visit: its open
    /// statistics' `openedAt` in epoch milliseconds, the thread itself not
    /// updated.
    pub fn opened_at(&self, id: &str, at: &str) {
        let resolved = self.native_id(id);
        let millis = at.parse::<jiff::Timestamp>().unwrap().as_millisecond();
        self.project_payload(
            &resolved,
            "'$.opens',json_object('openedAt',?2,'score',1,'picks',json_array())",
            &millis,
        );
    }
    /// The persisted dependency shape exercised by the real provider-free
    /// fork contract; this control performs no provider work.
    pub fn fork_from(&self, id: &str, source: &str, side_chat: bool) {
        let lineage = serde_json::json!({"parentThreadId":source,"rootThreadId":source,"relationshipToParent":"fork","sideChat":side_chat});
        let fork = serde_json::json!({"type":"run","threadId":source,"runId":self.read(source)["latestRunId"]});
        self.change(id, "lineage", lineage.clone());
        self.change(id, "forkedFrom", fork.clone());
        self.project_payload(id, "'$.lineage',json(?2)", &lineage.to_string());
        self.project_payload(id, "'$.forkedFrom',json(?2)", &fork.to_string());
        self.store().execute("INSERT INTO orchestration_v2_projection_context_transfers VALUES (?1,?2,?3,'fork','pending','{}')",
            [format!("fork:{id}"),source.to_owned(),id.to_owned()]).unwrap();
    }
    /// Inserts one synthetic `orchestration_v2_projection_turn_items` row
    /// using the qualified T3 snake_case types (`command_execution`,
    /// `file_change`, `file_search`, `web_search`, `dynamic_tool`), taking the
    /// row `type` column from `payload["type"]`.
    pub fn add_turn_item(
        &self,
        thread_id: &str,
        turn_item_id: &str,
        ordinal: i64,
        status: &str,
        updated_at: &str,
        payload: serde_json::Value,
    ) {
        let item_type = payload["type"].as_str().unwrap();
        let resolved = self.native_id(thread_id);
        let db = self.store();
        db.execute(
            "INSERT OR REPLACE INTO orchestration_v2_projection_turn_items(turn_item_id, thread_id, ordinal, type, status, updated_at, payload_json)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            instrukt_core::state_db::rusqlite::params![
                turn_item_id,
                resolved,
                ordinal,
                item_type,
                status,
                updated_at,
                payload.to_string(),
            ],
        )
        .unwrap();
        db.execute(
            "UPDATE orchestration_v2_projection_threads
             SET updated_at = CASE WHEN COALESCE(updated_at, '') < ?2 THEN ?2 ELSE updated_at END,
                 payload_json = json_set(payload_json, '$.updatedAt', CASE WHEN COALESCE(updated_at, '') < ?2 THEN ?2 ELSE updated_at END)
             WHERE thread_id = ?1",
            [resolved.as_str(), updated_at],
        )
        .unwrap();
    }
    /// Marks a thread as deleted in `orchestration_v2_projection_threads`
    /// while leaving its retained projection rows in place (representing a
    /// deleted fork-source ancestor whose content is still retained).
    pub fn mark_thread_deleted(&self, thread_id: &str, deleted_at: &str) {
        let resolved = self.native_id(thread_id);
        let db = self.store();
        db.execute(
            "UPDATE orchestration_v2_projection_threads
             SET deleted_at = ?2, updated_at = ?2,
                 payload_json = json_set(payload_json, '$.deletedAt', ?2, '$.updatedAt', ?2)
             WHERE thread_id = ?1",
            [resolved.as_str(), deleted_at],
        )
        .unwrap();
    }
    /// The native ids `t3 thread list --project <checkout> --json` lists.
    pub fn listed(&self, checkout: &std::path::Path) -> Vec<String> {
        let out = std::process::Command::new(&self.script)
            .envs(&self.environment)
            .args([
                "thread",
                "list",
                "--project",
                checkout.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        let listed: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
        listed
            .iter()
            .map(|thread| thread["threadId"].as_str().unwrap().to_owned())
            .collect()
    }
    pub fn archive(&self, id: &str) {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.change(id, "archived", true.into());
        self.change(id, "archivedAt", "2026-11-06T10:05:00Z".into());
    }
    /// The sessions issued so far, in order and without those of the runner's
    /// watch: read under the lock the fake's issue takes to reserve each
    /// number, so the count never goes back.
    pub fn issued(&self) -> usize {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.state.join("sessions.lock"))
            .unwrap();
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockShared).unwrap();
        let issued = std::fs::read_to_string(self.state.join("sessions"))
            .map_or(0, |n| n.trim().parse().unwrap());
        drop(lock);
        issued
    }
    /// How many `auth session revoke` launches were held so far.
    pub fn held_revokes(&self) -> usize {
        std::fs::read_dir(self.state.join("held-revokes")).map_or(0, Iterator::count)
    }
    /// Whether the `n`th held `auth session revoke` launch (from 1) is still
    /// running.
    pub fn held_revoke_running(&self, n: usize) -> bool {
        self.running(&format!("held-revokes/{n}"))
    }
    /// How many times `auth session revoke` was launched for `session`.
    pub fn revoke_attempts(&self, session: &str) -> usize {
        let call = format!("auth session revoke -- {session}");
        self.calls().iter().filter(|line| **line == call).count()
    }
    /// Whether the process whose pid the state file `record` holds is
    /// still running.
    fn running(&self, record: &str) -> bool {
        let Ok(pid) = std::fs::read_to_string(self.state.join(record)) else {
            return false;
        };
        std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }
    /// Lose this target's next send acknowledgment and hold its read-back.
    pub fn hold_show_after_send(&self, session: &str) {
        let session = self.native_id(session);
        self.flag(&format!("{session}.hold-show-after-send"), true);
    }
    /// The original held show is still running, even if another was launched.
    pub fn held_show_running(&self, session: &str) -> bool {
        let session = self.native_id(session);
        self.running(&format!("{session}.show-held"))
    }
    /// How many `auth session issue` launches were held so far.
    pub fn held_issues(&self) -> usize {
        std::fs::read_dir(self.state.join("held-issues")).map_or(0, Iterator::count)
    }
    /// Whether the `n`th held `auth session issue` launch (from 1) is still
    /// running: its process alive, neither ended by its caller nor released.
    pub fn held_issue_running(&self, n: usize) -> bool {
        let Ok(pid) = std::fs::read_to_string(self.state.join(format!("held-issues/{n}"))) else {
            return false;
        };
        std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }
    pub fn folder(&self, id: &str) -> PathBuf {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["checkout"].as_str().unwrap().into()
    }
    pub fn worktree(&self, id: &str) -> PathBuf {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["worktreePath"].as_str().unwrap().into()
    }
    pub fn worktree_if_present(&self, id: &str) -> Option<PathBuf> {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["worktreePath"].as_str().map(Into::into)
    }
    pub fn branch(&self, id: &str) -> Option<String> {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["branch"].as_str().map(ToOwned::to_owned)
    }
    pub fn worktree_base(&self, id: &str) -> String {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["base"].as_str().unwrap().into()
    }
    pub fn title_if_present(&self, id: &str) -> Option<String> {
        let id = self.native_id(id);
        let bytes = std::fs::read(self.state.join(format!("{id}.json")));
        if bytes
            .as_ref()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return None;
        }
        Some(
            serde_json::from_slice::<serde_json::Value>(&bytes.unwrap()).unwrap()["title"]
                .as_str()
                .unwrap()
                .to_owned(),
        )
    }
    pub fn title(&self, id: &str) -> String {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["title"].as_str().unwrap().into()
    }
    /// Whether thread `id` is marked settled.
    pub fn settled(&self, id: &str) -> bool {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["settled"].as_bool().unwrap_or(false)
    }
    pub fn message_count(&self, id: &str) -> usize {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["messages"].as_array().unwrap().len()
    }
    pub fn messages(&self, id: &str) -> String {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        serde_json::to_string(&self.read(id)["messages"]).unwrap()
    }
    pub fn message(&self, id: &str, n: usize) -> String {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["messages"][n]["text"]
            .as_str()
            .unwrap()
            .into()
    }
    /// Command id of the most recent non-queued user message recorded on thread `id`.
    pub fn active_command_id(&self, id: &str) -> Option<String> {
        let resolved = self.native_id(id);
        self.read(&resolved)["messages"]
            .as_array()?
            .iter()
            .rev()
            .find(|m| m["role"] == "user" && m["queued"] != true)
            .and_then(|m| m["id"].as_str())
            .map(str::to_owned)
    }
    /// Message text recorded on thread `id` under `command_id`, if present.
    pub fn message_by_command_id(&self, id: &str, command_id: &str) -> Option<String> {
        let resolved = self.native_id(id);
        self.read(&resolved)["messages"]
            .as_array()?
            .iter()
            .find(|m| m["id"].as_str() == Some(command_id))
            .and_then(|m| m["text"].as_str())
            .map(str::to_owned)
    }
    pub fn message_attachments(&self, id: &str, n: usize) -> Vec<ClaimedAttachment> {
        let resolved = self.native_id(id);
        let id = resolved.as_str();
        self.read(id)["messages"][n]["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| ClaimedAttachment {
                id: entry["id"].as_str().unwrap_or_default().to_owned(),
                name: entry["name"].as_str().unwrap_or_default().to_owned(),
                mime_type: entry["mimeType"].as_str().unwrap_or_default().to_owned(),
                size_bytes: entry["sizeBytes"].as_u64().unwrap_or(0) as usize,
                path: PathBuf::from(entry["path"].as_str().unwrap_or_default()),
            })
            .collect()
    }
    pub fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.state.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
    /// A developer's folder is one of their T3 projects: the fixture places
    /// one at `folder` unless a project already contains it.
    fn developer_folder(&self, folder: &Path) {
        if self.containing_project(folder).is_none() {
            self.add_project(folder);
        }
    }
    pub fn developer_starts_in(&self, checkout: &std::path::Path) -> String {
        self.developer_folder(checkout);
        let out = std::process::Command::new(&self.script)
            .envs(&self.environment)
            .args([
                "thread",
                "start",
                checkout.to_str().unwrap(),
                "A developer conversation.",
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().into()
    }
}
