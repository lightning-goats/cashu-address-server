// Offline test driver only. These functions never ship in the wallet bundle.
import {strict as assert} from "node:assert";
import {execFileSync} from "node:child_process";
import {createHash} from "node:crypto";
import {Socket} from "node:net";
import {createInterface} from "node:readline";

// The paired harness supplies one anonymous socket to its recovered issuer.
// Neither a wallet request nor a browser setting can select the test control.
export function inheritedMint(fd) {
    const pipe = new Socket({fd,readable:true,writable:true});
    const replies = createInterface({input:pipe})[Symbol.asyncIterator]();
    let tail = Promise.resolve();
    return {
        rpc(request) {
            const reply = tail.then(async()=>{
                pipe.write(JSON.stringify(request)+"\n");
                const line = await replies.next();
                assert(!line.done);
                return JSON.parse(line.value);
            });
            tail = reply.then(()=>{},()=>{});
            return reply;
        },
        async close() {
            await tail;
            pipe.end();
        }
    };
}

// Only the disposable cluster created by mcp-browser.sh. No addresses,
// ciphertext, route contents or operation identifiers in diagnostics.
export function restoreRoutes(root) {
    assert(/^\/tmp\/cas-browser\.[a-zA-Z0-9]{8}$/.test(root));
    const pg = process.env.CAS_TEST_PG_BIN;
    const cmd = (file,...args) => execFileSync(pg+"/"+file,args,{stdio:["ignore","pipe","pipe"],timeout:30000});
    const query = sql => cmd("psql","-XqAt","-h",root,"-U","cas_migrate","-d","cashu_address",
        "-v","ON_ERROR_STOP=1","-c",sql);
    const digest = () => {
        const rows = query("SELECT json_agg(a ORDER BY pubkey) FROM account a;"+
            "SELECT json_agg(a ORDER BY domain,name) FROM address a;"+
            "SELECT json_agg(w ORDER BY owner,domain,version) FROM wallet_route w;"+
            "SELECT json_agg(c ORDER BY domain,name) FROM direct_cashu_consent c;");
        assert.equal(query("SELECT count(*) FROM direct_cashu_route").toString().trim(),"2");
        return createHash("sha256").update(rows).digest("hex");
    };
    const before = digest();
    const checkpoint = root+"/checkpoint", copy = root+"/recovered";
    cmd("pg_basebackup","-h",root,"-U","fixture","-D",checkpoint,"--checkpoint=fast",
        "--wal-method=stream","--manifest-checksums=SHA256");
    cmd("pg_verifybackup",checkpoint);
    cmd("pg_ctl","-D",root+"/db","-m","fast","-w","stop");
    execFileSync("cp",["-a","--",checkpoint,copy],{stdio:"pipe"});
    cmd("pg_verifybackup",copy);
    cmd("pg_ctl","-D",copy,"-l",root+"/recovered.log","-o",
        "-c listen_addresses='' -c unix_socket_directories='"+root+"'","-w","start");
    assert.equal(digest(),before);
}
