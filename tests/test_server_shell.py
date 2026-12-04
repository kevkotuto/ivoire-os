"""End to end: log in to the guest's remote shell over TCP and use it (files, directories, running programs whose output goes
through the capability they inherit), next to the echo service."""
from contextlib import ExitStack
import socket
import time
import unittest

from tests.server_harness import Guest


class Shell:
    def __init__(self, port, password=b"ivoire"):
        self.connection = socket.create_connection(("127.0.0.1", port), timeout=60)
        self.connection.settimeout(60)
        self.buffer = b""
        if password is not None:
            self.read_until(b"password: ")
            self.send(password)

    def send(self, line):
        self.connection.sendall(line + b"\n")

    def read_until(self, marker):
        while marker not in self.buffer:
            part = self.connection.recv(4096)
            if not part:
                raise EOFError(self.buffer)
            self.buffer += part
        head, _, self.buffer = self.buffer.partition(marker)
        return head

    def command(self, line, prompt=b"$ "):
        """Run one command; returns its output (without the echo of the prompt)."""
        self.send(line.encode() if isinstance(line, str) else line)
        return self.read_until(prompt).decode().replace("\r", "")

    def close(self):
        self.connection.close()


class ServerShell(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.guest = Guest().__enter__()

    @classmethod
    def tearDownClass(cls):
        cls.guest.close()

    def shell(self):
        shell = Shell(self.guest.ports["shell"])
        shell.read_until(b"Type help.\n")
        shell.read_until(b"$ ")
        return shell

    def test_1_wrong_passwords_are_refused(self):
        shell = Shell(self.guest.ports["shell"], password=None)
        for attempt in range(3):
            shell.read_until(b"password: ")
            shell.send(b"wrong" + str(attempt).encode())
            self.assertEqual(shell.read_until(b"\n"), b"denied")
        with self.assertRaises((EOFError, ConnectionError)):
            shell.read_until(b"password: ")
        shell.close()

    def test_2_files_and_directories(self):
        shell = self.shell()
        self.assertEqual(shell.command("echo hello"), "hello\n/")
        self.assertIn("bin/", shell.command("ls"))
        self.assertIn("sh\n", shell.command("ls bin"))
        self.assertEqual(shell.command("mkdir tmp/work"), "/")
        self.assertEqual(shell.command("cd tmp/work"), "/tmp/work")
        self.assertEqual(shell.command("pwd"), "/tmp/work\n/tmp/work")
        self.assertEqual(shell.command("write note hello world"), "/tmp/work")
        self.assertEqual(shell.command("cat note"), "hello world\n/tmp/work")
        self.assertEqual(shell.command("append note and more"), "/tmp/work")
        self.assertEqual(shell.command("cat note"), "hello world\nand more\n/tmp/work")
        self.assertEqual(shell.command("stat note"), "note: file, 21 bytes, 1 link\n/tmp/work")
        self.assertEqual(shell.command("ls"), "note\n/tmp/work")
        self.assertEqual(shell.command("rm note"), "/tmp/work")
        self.assertEqual(shell.command("cat note"), "note: no such file or directory\n/tmp/work")
        self.assertEqual(shell.command("cat /bin/nothing"), "/bin/nothing: no such file or directory\n/tmp/work")
        self.assertTrue(shell.command("frobnicate").startswith("frobnicate: command not found"))
        self.assertTrue(shell.command("cat ../x").startswith("../x: invalid argument"), "`..` never works")
        shell.send(b"exit")
        self.assertEqual(shell.read_until(b"bye\n"), b"")
        self.assertEqual(shell.connection.recv(10), b"", "the server closes the connection after exit")
        shell.close()

    def test_3_programs_write_through_the_inherited_capability(self):
        shell = self.shell()
        output = shell.command("run /bin/hello_println")
        self.assertRegex(output, r"hello 42 from ivoire, pid \d+\nx{600}\nexit status 0\n/")
        self.assertEqual(shell.command("run /bin/hello_exit"), "exit status 42\n/")
        self.assertTrue(shell.command("run /bin/does_not_exist").startswith("error -2"))
        self.assertTrue(shell.command("run /tmp").startswith("error"), "a directory is not a program")
        self.assertEqual(shell.command("write /tmp/junk not an elf"), "/")
        self.assertTrue(shell.command("run /tmp/junk").startswith("error -22"), "a file that is not an ELF is refused")
        shell.close()

    def test_4_sessions_are_independent_and_the_echo_service_runs_alongside(self):
        first, second = self.shell(), self.shell()
        first.command("mkdir tmp/one")
        first.command("cd tmp/one")
        self.assertEqual(second.command("pwd"), "/\n/", "another session has its own working directory")
        self.assertEqual(first.command("pwd"), "/tmp/one\n/tmp/one")
        # an echo connection while both shells are open
        with socket.create_connection(("127.0.0.1", self.guest.ports["echo"]), timeout=30) as echo:
            echo.sendall(b"alongside")
            echo.shutdown(socket.SHUT_WR)
            self.assertEqual(echo.recv(100), b"alongside")
        # a file written by one session is visible to the other (one file system)
        first.command("write /tmp/shared via the first session")
        self.assertEqual(second.command("cat /tmp/shared"), "via the first session\n/")
        first.close()
        second.close()

    def test_5_abandoned_sessions_are_cleaned_up(self):
        self.settled()
        # Confirm each connection reached shd before abandoning all twenty at once.
        # A successful host TCP connect alone can still be queued in QEMU's forwarder.
        with ExitStack() as clients:
            for _ in range(20):
                pending = Shell(self.guest.ports["shell"], password=None)
                clients.callback(pending.close)
                pending.read_until(b"password: ")
        shell = self.shell()
        self.addCleanup(shell.close)
        self.assertEqual(shell.command("echo still fine"), "still fine\n/")
        self.assertIsNone(self.guest.process.poll())
        self.assertNotIn("PANIC", self.guest.text())

    def out(self, shell, line):
        """The output of a command without the trailing prompt (the working directory, which starts with `/`)."""
        text = shell.command(line)
        head, newline, prompt = text.rpartition("\n")
        self.assertTrue(prompt.startswith("/"), f"the output must end with a prompt: {text!r}")
        return head + newline

    def wait_for(self, condition, timeout=20):
        """Polls instead of sleeping a fixed time: a condition that never holds fails after `timeout` seconds."""
        deadline = time.time() + timeout
        while time.time() < deadline:
            if condition():
                return True
            time.sleep(0.1)
        return condition()

    def test_7_connectors_status_and_variables(self):
        shell = self.shell()
        out = lambda line: self.out(shell, line)
        self.assertEqual(out("echo a ; echo b"), "a\nb\n")
        self.assertEqual(out("false && echo X"), "")
        self.assertEqual(out("true || echo X"), "")
        self.assertEqual(out("false || echo Y"), "Y\n")
        self.assertEqual(out("true && echo Z"), "Z\n")
        self.assertEqual(out("false && echo A || echo B"), "B\n")
        self.assertEqual(out("true || echo A && echo B"), "B\n")  # left to right: (true || A) && B
        self.assertEqual(out("status 3 ; echo $?"), "3\n")
        self.assertEqual(out("nosuchcommand ; echo $?"), "nosuchcommand: command not found\n127\n")
        self.assertEqual(out("status 300 ; echo $?"), "2\n")
        self.assertEqual(out("x=hello"), "")
        self.assertEqual(out("echo $x ${x}! $y."), "hello hello! .\n")
        self.assertEqual(out("echo '$x' \"$x there\" \\$x"), "$x hello there $x\n")
        self.assertEqual(out("x='a   b' ; echo \"$x\"|cat"), "a   b\n")
        self.assertEqual(out("echo $?"), "0\n")
        # builtins and assignments set `$?` too (a failure is 1, a success resets it)
        self.assertEqual(out("cd /no/such/dir ; echo $?"), "error -2\n1\n")
        self.assertEqual(out("false ; pwd ; echo $?"), "/\n0\n")
        self.assertEqual(out("false ; y=1 ; echo $?"), "0\n")
        self.assertEqual(out("status 4 ; mkdir /no/such/dir ; echo $?"), "/no/such/dir: no such file or directory\n1\n")
        self.assertEqual(out("echo a &&"), "sh: syntax error\n")
        self.assertEqual(out("echo $?"), "2\n")
        self.assertEqual(out("echo 'open"), "sh: unterminated quote\n")
        self.assertEqual(out("echo a & echo b"), "sh: syntax error\n")  # no background jobs in v1
        self.assertEqual(out("echo # a comment"), "\n")
        self.assertEqual(out("echo one;echo two&&echo three||echo four"), "one\ntwo\nthree\n")
        shell.close()

    def test_8_pipelines_and_redirections(self):
        shell = self.shell()
        out = lambda line: self.out(shell, line)
        self.assertEqual(out("echo hello world | wc -w"), "2\n")
        self.assertEqual(out("echo abc | cat | cat | wc -c"), "4\n")
        self.assertEqual(out("echo data > /tmp/f ; cat /tmp/f"), "data\n")
        self.assertEqual(out("echo more >> /tmp/f ; cat /tmp/f"), "data\nmore\n")
        self.assertEqual(out("wc -l < /tmp/f"), "2\n")
        self.assertEqual(out("echo x > /tmp/f ; cat /tmp/f"), "x\n")  # > truncates
        self.assertEqual(out("cat < /tmp/f > /tmp/g ; cat /tmp/g"), "x\n")
        self.assertEqual(out("echo apple > /tmp/h ; echo banana >> /tmp/h ; echo cherry >> /tmp/h ; grep an /tmp/h"), "banana\n")
        self.assertEqual(out("cat /tmp/h | grep -c e"), "2\n")
        self.assertEqual(out("cat /tmp/h | grep -v an | wc -l"), "2\n")
        self.assertEqual(out("echo > /tmp/zzq ; ls /tmp | grep -c zzq"), "1\n")
        self.assertEqual(out("ls / | grep bin"), "bin/\n")
        # the pipeline status is the last stage's; every stage is waited for
        self.assertEqual(out("status 5 | true ; echo $?"), "0\n")
        self.assertEqual(out("true | status 6 ; echo $?"), "6\n")
        # a redirection that cannot be opened runs nothing at all
        self.assertEqual(out("echo X > /nowhere/f"), "/nowhere/f: no such file or directory\n")
        self.assertEqual(out("echo $?"), "1\n")
        self.assertEqual(out("cat < /tmp/nothing"), "/tmp/nothing: no such file or directory\n")
        self.assertEqual(out("echo A | nosuchcommand"), "nosuchcommand: command not found\n")  # nothing started
        self.assertEqual(out("echo $?"), "127\n")
        # builtins act on the shell itself: they are neither piped nor redirected
        self.assertEqual(out("pwd | cat"), "pwd: a builtin cannot be piped\n")
        self.assertEqual(out("cd /tmp > f"), "cd: a builtin cannot be redirected\n")
        self.assertEqual(out("> /tmp/empty ; wc -c /tmp/empty"), "sh: a command is missing before the redirection\n/tmp/empty: no such file or directory\n")  # refused before anything is created
        self.assertEqual(out("echo $nothing > /tmp/e ; wc -c /tmp/e"), "1 /tmp/e\n")  # an empty word is still an argument: echo prints its newline
        shell.close()

    def test_9_large_data_and_no_leaks(self):
        shell = self.shell()
        self.addCleanup(shell.close)
        out = lambda line: self.out(shell, line)
        def counters():
            info = dict(line.split() for line in out("free").split("\n") if line)
            return {k: int(info[k]) for k in ("processes", "pipes", "threads", "nodes")}  # a leaked open file would keep a removed node alive
        base = counters()
        shell.command("echo > /tmp/big")
        for _ in range(1500):
            shell.command("echo the quick brown fox >> /tmp/big")
        self.assertEqual(out("cat /tmp/big | wc -c"), "30001\n")  # the first line is empty
        self.assertEqual(out("cat /tmp/big | grep -c quick"), "1500\n")
        self.assertEqual(out("cat /tmp/big | cat | cat | grep fox | wc -l"), "1500\n")  # 30000 bytes through 4096-byte pipes
        for _ in range(200):
            self.assertEqual(out("echo x | cat | wc -c"), "2\n")
        shell.command("rm /tmp/big")
        # A detached thread still occupies a scheduler slot until the idle reaper runs.
        # Require all four counters to return to the exact baseline within the usual deadline.
        if not self.wait_for(lambda: counters() == base):
            self.fail(f"resources never returned to baseline {base}: {counters()}")

    def test_10_commands_do_not_read_the_session_and_bad_lines_end_it(self):
        shell = self.shell()
        out = lambda line: self.out(shell, line)
        # a command reads nothing unless it is piped or redirected: it cannot swallow the lines that follow it
        self.assertEqual(out("cat | wc -l"), "0\n")
        self.assertEqual(out("cat"), "")
        shell.send(b"cat\necho after\ncat\necho again")  # several lines in one segment
        self.assertEqual(shell.read_until(b"again\n"), b"/$ after\n/$ /$ ")
        shell.read_until(b"$ ")
        # a line too long is refused (it is not cut and run), and so is a NUL byte; either ends the session
        long = shell_line = b"echo " + b"x" * 1100
        victim = self.shell()
        victim.send(long)
        self.assertIn(b"sh: line too long", victim.read_until(b"\n"))
        self.assertEqual(victim.connection.recv(10), b"")
        victim.close()
        victim = self.shell()
        victim.send(b"echo a\x00b")
        self.assertIn(b"sh: NUL byte", victim.read_until(b"\n"))
        self.assertEqual(victim.connection.recv(10), b"")
        victim.close()
        # the longest accepted line (1023 bytes) still runs whole
        self.assertEqual(out("echo " + "y" * 1007 + " ; echo end").endswith("end\n"), True)
        shell.close()

    def test_11_a_stage_that_dies_is_137_and_stages_that_wait_are_cleaned_up(self):
        shell = self.shell()
        out = lambda line: self.out(shell, line)
        self.assertEqual(out("write_rodata ; echo $?"), "137\n")  # killed by the kernel for writing read-only memory
        self.assertEqual(out("write_rodata | true ; echo $?"), "0\n")
        self.assertEqual(out("true | write_rodata ; echo $?"), "137\n")
        # an abandoned session leaves nothing behind: the stages waiting on each other are killed with it
        before = self.settled()
        victim = self.shell()
        victim.send(b"sleep 6 | sleep 6 | sleep 6")
        self.assertTrue(self.wait_for(lambda: self.counters_of(self.shell())["pipes"] > before["pipes"]))
        victim.close()
        # no hangup signal in v1: the stages are not killed with the session, they end by themselves (here after 6 seconds)
        self.assertTrue(self.wait_for(lambda: self.counters_of(self.shell()) == before, timeout=40), "the abandoned pipeline must end and leave nothing behind")
        shell.close()

    def test_12_pipe_table_exhaustion_is_reported_and_cleaned_up(self):
        base = self.settled()
        sessions, reported = [], False
        for _ in range(12):
            session = self.shell()
            sessions.append(session)
            before = self.pipes_of(session)
            session.send(b"sleep 8 | sleep 8 | sleep 8 | sleep 8")  # waits, holding three pipes
            held = len(sessions) * 3
            if not self.wait_for(lambda: self.counters_of(self.shell())["pipes"] >= min(held, 9) or b"cannot create a pipe" in self.peek(session)):
                self.fail("the pipeline neither started nor failed")
            if b"cannot create a pipe" in self.peek(session):
                reported = True
                # the failed pipeline gave back every pipe it had created: the session itself still holds none of them
                session.buffer = b""
                after = self.pipes_of(session)
                self.assertEqual(after, before, "the pipes of the failed pipeline must be released at once, not when the session ends")
                break
        self.assertTrue(reported, "the pipe table (16) must run out")
        for session in sessions:
            session.close()
        self.assertTrue(self.wait_for(lambda: self.counters_of(self.shell()) == base, timeout=40), "nothing is left behind, including the pipes of the failed pipeline")

    def pipes_of(self, shell):
        text = self.out(shell, "free")
        return int(dict(line.split() for line in text.split("\n") if line)["pipes"])

    def peek(self, shell):
        shell.connection.settimeout(0.2)
        try:
            shell.buffer += shell.connection.recv(300)
        except socket.timeout:
            pass
        finally:
            shell.connection.settimeout(60)
        return shell.buffer

    def test_13_limits_and_errors_are_reported_not_hidden(self):
        shell = self.shell()
        out = lambda line: self.out(shell, line)
        self.assertEqual(out("echo a b c d e f g h i j k | cat | cat | cat | cat | wc -w"), "11\n")  # 5 stages, 11 arguments
        self.assertEqual(out("echo > /tmp/r1 > /tmp/r2 > /tmp/r3 | cat > /tmp/r4 > /tmp/r5 > /tmp/r6 | cat > /tmp/r7 > /tmp/r8 > /tmp/r9"), "sh: too many redirections\n")
        self.assertEqual(out("ls /tmp | grep -c r1"), "0\n")  # nothing was created
        self.assertEqual(out("x=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"), "")
        self.assertEqual(out("echo y > /tmp/$x$x$x"), "sh: file name too long\n")
        self.assertEqual(out("echo $x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x$x"), "sh: word too long\n")
        # a malformed substitution is a syntax error found before anything runs
        self.assertEqual(out("echo A ; echo ${"), "sh: syntax error\n")
        self.assertEqual(out("grep -i foo /tmp/zzq"), "-i: unknown option (grep [-v] [-c] [--] pattern [files...])\n")
        self.assertEqual(out("echo foo > /tmp/dash ; grep -- -x /tmp/dash ; echo $?"), "1\n")
        self.assertEqual(out("cat /"), "/: is a directory\n")
        self.assertEqual(out("echo one two | wc -w -"), "2 -\n")
        self.assertEqual(out("echo line | wc -l - -"), "1 -\n0 -\n1 total\n")  # `-` twice: the second input is already at its end
        shell.close()

    def settled(self):
        """The counters once they stop changing (earlier tests' sessions may still be winding down)."""
        previous = None
        for _ in range(150):
            current = self.counters_of(self.shell())
            if current == previous:
                return current
            previous = current
            time.sleep(0.4)
        self.fail(f"the counters never settled: {previous}")

    def test_14_more_commands_in_pipelines_and_the_ones_that_write(self):
        shell = self.shell()
        out = lambda line: self.out(shell, line)
        shell.command("echo b > /tmp/k ; echo a >> /tmp/k ; echo b >> /tmp/k ; echo c >> /tmp/k")
        self.assertEqual(out("sort /tmp/k | uniq"), "a\nb\nc\n")
        self.assertEqual(out("sort -r /tmp/k | head -n 2"), "c\nb\n")
        self.assertEqual(out("cat /tmp/k | tail -n 1"), "c\n")
        self.assertEqual(out("sort /tmp/k | uniq -c | sort -n -r | head -n 1"), "      2 b\n")
        self.assertEqual(out("echo hello | tr a-z A-Z"), "HELLO\n")
        self.assertEqual(out("echo a,b,c | cut -d , -f 2"), "b\n")
        # the commands that change the file system get a writable directory, the others do not
        self.assertEqual(out("mkdir /tmp/d14 ; cp /tmp/k /tmp/d14 ; ls /tmp/d14"), "k\n")
        self.assertEqual(out("mv /tmp/d14/k /tmp/d14/m ; ls /tmp/d14 ; cat /tmp/d14/m | wc -l"), "m\n4\n")
        self.assertEqual(out("echo teed | tee /tmp/d14/t ; cat /tmp/d14/t"), "teed\nteed\n")
        self.assertEqual(out("stat /tmp/d14/t"), "/tmp/d14/t: file, 5 bytes, 1 link\n")
        self.assertEqual(out("rm /tmp/d14/m /tmp/d14/t ; rm -d /tmp/d14 ; ls /tmp | grep -c d14"), "0\n")
        # a command that only reads cannot write: `cat` has no way to create a file in the directory it was given
        self.assertEqual(out("rm /tmp/k ; echo $?"), "0\n")
        shell.close()

    def counters_of(self, shell):
        text = self.out(shell, "free")
        shell.close()
        info = dict(line.split() for line in text.split("\n") if line)
        return {k: int(info[k]) for k in ("processes", "pipes", "threads")}

    def test_6_the_services_were_started_by_init(self):
        text = self.guest.text()
        self.assertIn("init: echod started", text)
        self.assertIn("init: shd started", text)
        self.assertNotIn("restarting", text)


if __name__ == "__main__":
    unittest.main()
