//! Apps in windows of their own. The windows are scripts that run until they are told to end, or
//! until the test's folder is gone.

use super::*;

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
#[test]
fn needs_a_mac_with_apple_silicon() {
    let fixture = Fixture::new("");
    fixture.write("a.apk", "");
    for args in [&["profiles"][..], &["open", "a.apk"], &["stop", "x"]] {
        let reply = fixture.run(&[&["droidsim"], args].concat());
        reply.error("DROIDSIM_NOT_SET_UP");
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod windows {
    use super::*;
    use crate::apps::matches;

    /// What the Android CLI does. `app` and `endpoint` come from the test.
    const CLI: &str = r#"
case "$*" in
*'profiles --names') printf 'phone\ntablet\n\n my own \n';;
*' ping') [ -e "$folder/answers" ] || exit 3;;
*' quit') [ -e "$folder/app-runs" ] || exit 3; echo asked >"$folder/quit";;
*--window)
  rm -f "$folder/quit"
  echo $$ >"$folder/app-runs"
  app; ended=$?
  rm "$folder/app-runs"; exit "$ended";;
*' adbd '*)
  # The real one starts it as a child, and ends with it.
  sleep "${endpoint_starts:-0}"
  shift 2
  "$folder/.android/cli/packs/1.2/apksim/bin/apksim" "$@" & child=$!
  trap 'kill $child' TERM
  wait $child; exit $?;;
*) exit 9;;
esac
"#;
    const UNTIL_QUIT: &str = "app() { while [ -e \"$folder/droidsim\" ] && [ ! -e \"$folder/quit\" ]; do sleep 0.05; done; }";
    const LISTS: &str = "while [ -e \"$folder/droidsim\" ]; do sleep 0.05; done";

    const POLL: Duration = Duration::from_millis(50);

    struct Sim {
        fixture: Fixture,
        /// Nobody else has it, as the list of processes is that of the whole Mac.
        package: String,
    }

    impl Sim {
        fn new(app: &str, endpoint: &str) -> Self {
            let fixture = Fixture::new("exit 9");
            let name = fixture.root.file_name().unwrap().to_str().unwrap();
            let name = name.replace(|it: char| !it.is_ascii_alphanumeric(), "_");
            let package = format!("com.x{name}");
            fixture.link("android-cli", ".android/bin/android-cli");
            fixture.write("droidsim", format!("{app}\n{CLI}"));
            let program = ".android/cli/packs/1.2/apksim/bin/apksim";
            let folder = fixture.root.display();
            let script = format!(
                "#!/bin/sh\nfolder='{folder}'\necho $$ >\"$folder/endpoint-runs\"\n{endpoint}\n"
            );
            fixture.write(program, script);
            let mode = fs::Permissions::from_mode(0o755);
            fs::set_permissions(fixture.path(program), mode).unwrap();
            fixture.write("a.apk", "an app");
            fixture.link("aapt2", "sdk/build-tools/36.0.0/aapt2");
            let badging = format!("echo \"package: name='{package}'\"");
            fixture.write("aapt2-36.0.0", badging);
            Self { fixture, package }
        }

        fn window() -> Self {
            Self::new(UNTIL_QUIT, LISTS)
        }

        fn command(&self, args: &[&str]) -> Command {
            let mut command = self.fixture.bare(&[&["droidsim"], args].concat());
            command.env("ANDROID_HOME", self.fixture.path("sdk"));
            command
        }

        fn does(&self, args: &[&str]) -> Reply {
            Reply::from(self.command(args).output().unwrap())
        }

        fn instance(&self, profile: &str) -> String {
            format!("adbuddy-{}-{profile}", self.package)
        }

        /// Opens the app and returns once both programs of the window run.
        fn open(&self) -> (Child, String, String) {
            let child = start(&mut self.command(&["open", "a.apk"]));
            let app = self.fixture.wait_for("app-runs");
            (child, app, self.fixture.wait_for("endpoint-runs"))
        }

        /// The process that follows another one.
        fn next(&self, name: &str, old: &str) -> String {
            let new = || Some(self.fixture.wait_for(name)).filter(|it| it != old);
            let mut tries = (0..500).map(|_| std::thread::sleep(Duration::from_millis(20)));
            tries.find_map(|()| new()).unwrap()
        }

        /// What the Android CLI was asked, without questions about what is there.
        fn calls(&self) -> Vec<String> {
            let calls = self.fixture.lines("droidsim-calls").into_iter();
            calls.filter(|it| !it.ends_with(" ping")).collect()
        }
    }

    /// Waits for it with its input open, as closing that leaves the window alone.
    fn end(mut child: Child) -> Output {
        let _input = child.stdin.take();
        child.wait_with_output().unwrap()
    }

    fn runs(pid: &str) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid.parse().unwrap(), 0) == 0 }
    }

    #[test]
    fn lists_profiles() {
        let sim = Sim::window();
        matches(
            &sim.fixture,
            "droidsim-profiles.json",
            &mut sim.command(&["profiles"]),
        );
        sim.fixture
            .write("droidsim", "echo 'droidsim: no profiles' >&2; exit 2");
        let reply = sim.does(&["profiles"]);
        let error = reply.error("DROIDSIM_FAILED");
        assert_eq!(error["message"], "no profiles");
        assert_eq!(error["details"]["step"], "profiles");
    }

    #[test]
    fn opens_an_app_until_its_window_closes() {
        let sim = Sim::window();
        let mut command = sim.command(&["open", "a.apk", "--profile", "tablet"]);
        let child = start(&mut command);
        sim.fixture.wait_for("app-runs");
        let endpoint = sim.fixture.wait_for("endpoint-runs");
        sim.fixture.write("quit", "");
        let output = end(child);
        assert!(is_gone(&endpoint));

        let instance = sim.instance("tablet");
        let text = String::from_utf8(output.stdout).unwrap();
        let first = text.lines().next().unwrap();
        let first = one_object(format!("{first}\n").as_bytes());
        let serial = first["data"]["serial"].as_str().unwrap();
        let port: u16 = serial.strip_prefix("emulator-").unwrap().parse().unwrap();
        assert!((5554..=5584).contains(&port) && port.is_multiple_of(2));
        let folder = sim.fixture.root.display();
        // Both start at the same time.
        let mut calls = sim.calls();
        calls.sort_by_key(|call| call.contains(" adbd "));
        assert_eq!(
            calls,
            [
                format!(
                    "1 apksim -- {folder}/a.apk --profile tablet --instance {instance} --window"
                ),
                format!("1 apksim -- adbd --instance {instance} --port {}", port + 1),
            ]
        );
        let text = text.replace(serial, "emulator-5584");
        let text = text.replace(&sim.package, "com.example");
        matches_contract(&sim.fixture, "droidsim.jsonl", &text);
    }

    #[test]
    fn a_window_outlives_whoever_opened_it() {
        for how in ["SIGTERM", "SIGINT", "input", "SIGKILL"] {
            let sim = Sim::window();
            let (mut child, app, endpoint) = sim.open();
            match how {
                "SIGTERM" => signal(&child, libc::SIGTERM),
                "SIGINT" => signal(&child, libc::SIGINT),
                "SIGKILL" => signal(&child, libc::SIGKILL),
                _ => drop(child.stdin.take()),
            }
            let input = child.stdin.take();
            let output = child.wait_with_output().unwrap();
            drop(input);
            if how != "SIGKILL" {
                let (exit, lines) = said(output);
                assert_eq!(exit, Some(0), "{how}");
                assert_eq!(lines.last().unwrap()["data"]["ended"], "detached", "{how}");
            }
            std::thread::sleep(Duration::from_millis(200));
            assert!(runs(&app) && runs(&endpoint), "{how}");

            // Anybody can close it then.
            let instance = sim.instance("phone");
            let stopped = sim.command(&["stop", &instance]).output().unwrap();
            assert!(is_gone(&app) && is_gone(&endpoint), "{how}");
            let answer = String::from_utf8(stopped.stdout).unwrap();
            let answer = answer.replace(&sim.package, "com.example");
            matches_contract(&sim.fixture, "droidsim-stop.json", &answer);
        }
    }

    #[test]
    fn closes_what_is_left_of_a_window() {
        let sim = Sim::window();
        let (child, app, endpoint) = sim.open();
        signal(&child, libc::SIGKILL);
        child.wait_with_output().unwrap();
        sim.fixture.write("quit", "");
        assert!(is_gone(&app) && runs(&endpoint));
        // One whose name only starts the same is another window.
        let (open, other) = (sim.instance("phone"), sim.instance("phone-2"));
        assert_eq!(sim.does(&["stop", &other]).data()["wasOpen"], false);
        assert!(runs(&endpoint));
        assert_eq!(sim.does(&["stop", &open]).data()["wasOpen"], true);
        assert!(is_gone(&endpoint));

        // Opening it again ends that too, as the window would be listed twice.
        fs::remove_file(sim.fixture.path("quit")).unwrap();
        fs::remove_file(sim.fixture.path("endpoint-runs")).unwrap();
        let (child, _, old) = sim.open();
        signal(&child, libc::SIGKILL);
        child.wait_with_output().unwrap();
        sim.fixture.write("quit", "");
        let gone = || !sim.fixture.path("app-runs").exists();
        assert!((0..300).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            gone()
        }));
        fs::remove_file(sim.fixture.path("quit")).unwrap();
        let (child, app, _) = sim.open();
        assert!(is_gone(&old));
        sim.does(&["stop", &open]).data();
        assert!(is_gone(&app));
        let (exit, lines) = said(end(child));
        assert_eq!(exit, Some(0));
        // Whoever closed it is not told that its endpoint failed.
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[1]["data"]["ended"], "closed");
    }

    #[test]
    fn nothing_is_left_in_adb_of_an_app_that_ended_at_once() {
        let app = "endpoint_starts=0.7; app() { echo 'droidsim: wrong ABI' >&2; return 2; }";
        let sim = Sim::new(app, LISTS);
        let (_, lines) = said(sim.command(&["open", "a.apk"]).output().unwrap());
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[1]["error"]["message"], "wrong ABI");
        // It started after its app had ended.
        std::thread::sleep(Duration::from_secs(1));
        let ps = Command::new("/bin/ps").args(["-xwwo", "command="]).output();
        let ps = String::from_utf8_lossy(&ps.unwrap().stdout).into_owned();
        assert!(!ps.contains(&sim.package));
        assert_eq!(
            sim.does(&["stop", &sim.instance("phone")]).data()["wasOpen"],
            false
        );
    }

    #[test]
    fn a_window_that_closes_slowly_is_gone_when_stop_answers() {
        let slow = format!("{UNTIL_QUIT}\napp_ends() {{ sleep 1.5; }}");
        let slow = slow.replace("done; }", "done; app_ends; }");
        let sim = Sim::new(&slow, LISTS);
        let (child, app, endpoint) = sim.open();
        let instance = sim.instance("phone");
        // Somebody opens it again meanwhile, which has to wait.
        let stop = start(&mut sim.command(&["stop", &instance]));
        sim.fixture.wait_for("quit");
        let again = start(&mut sim.command(&["open", "a.apk"]));
        assert_eq!(
            Reply::from(stop.wait_with_output().unwrap()).data()["wasOpen"],
            true
        );
        assert!(!runs(&app) && !runs(&endpoint));
        assert_eq!(said(end(child)).1[1]["data"]["ended"], "closed");

        let (app, endpoint) = (
            sim.next("app-runs", &app),
            sim.next("endpoint-runs", &endpoint),
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(runs(&app) && runs(&endpoint));
        sim.does(&["stop", &instance]).data();
        let (_, lines) = said(end(again));
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    #[test]
    fn a_closing_window_may_answer_anything() {
        let reset = "echo 'droidsim ctl: connection reset' >&2";
        for (says, exit, by_hand) in [
            (reset, "exit 1", false),
            ("sleep 60", "exit 0", false),
            // Somebody closed it just before.
            (reset, "exit 1", true),
            ("sleep 60", "exit 0", true),
        ] {
            let slow = UNTIL_QUIT.replace("done; }", "done; sleep 1.2; }");
            let again = format!(
                "case \"$*\" in *' quit') if [ -e \"$folder/quit\" ]; then {says}; {exit}; fi;; esac"
            );
            let sim = Sim::new(&format!("{slow}\n{again}"), LISTS);
            let (mut child, app, endpoint) = sim.open();
            // Nobody else cleans up.
            child.kill().unwrap();
            child.wait().unwrap();
            if by_hand {
                sim.fixture.write("quit", "");
            }
            let instance = sim.instance("phone");
            assert_eq!(sim.does(&["stop", &instance]).data()["wasOpen"], true);
            assert!(!runs(&app) && !runs(&endpoint), "{says}");
        }
    }

    #[test]
    fn an_endpoint_that_ends_well_before_its_window_is_no_news() {
        let leaves =
            "while [ -e \"$folder/droidsim\" ] && [ ! -e \"$folder/leave\" ]; do sleep 0.05; done";
        let sim = Sim::new(UNTIL_QUIT, leaves);
        let (child, _, endpoint) = sim.open();
        sim.fixture.write("leave", "");
        std::thread::sleep(Duration::from_millis(2800));
        assert!(!runs(&endpoint));
        sim.fixture.write("quit", "");
        let (_, lines) = said(end(child));
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    #[test]
    fn says_what_is_left_of_a_closed_window() {
        let stays = format!("trap '' TERM\n{LISTS}");
        let sim = Sim::new(UNTIL_QUIT, &stays);
        let (mut child, app, endpoint) = sim.open();
        child.kill().unwrap();
        child.wait().unwrap();
        let instance = sim.instance("phone");
        for args in [&["stop", instance.as_str()][..], &["open", "a.apk"]] {
            let reply = sim.does(args);
            let error = reply.error("DROIDSIM_FAILED");
            assert_eq!(error["details"]["step"], "leftover");
            assert_eq!(error["details"]["instance"], instance);
            let hint = error["hint"].as_str().unwrap();
            assert!(!hint.contains("droidsim stop"), "{hint}");
        }
        assert!(!runs(&app) && runs(&endpoint));
    }

    #[test]
    fn a_window_that_never_answers_holds_nobody_up_for_long() {
        let hangs = format!(
            "{UNTIL_QUIT}\ncase \"$*\" in *' ping'|*' quit') [ ! -e \"$folder/app-runs\" ] || exec sleep 60;; esac"
        );
        let sim = Sim::new(&hangs, LISTS);
        let (mut child, app, endpoint) = sim.open();
        let started = std::time::Instant::now();
        sim.does(&["open", "a.apk"]).error("DROIDSIM_ALREADY_OPEN");
        sim.does(&["stop", &sim.instance("phone")]).error("TIMEOUT");
        assert!(started.elapsed() < Duration::from_secs(14));
        assert!(runs(&app) && runs(&endpoint));
        sim.fixture.write("quit", "");
        child.wait().unwrap();
    }

    #[test]
    fn a_window_that_stays_open_is_not_called_closed() {
        let stays = "app() { while [ -e \"$folder/droidsim\" ]; do sleep 0.05; done; }";
        let sim = Sim::new(stays, LISTS);
        let (child, app, endpoint) = sim.open();
        let stop = start(&mut sim.command(&["stop", &sim.instance("phone")]));
        sim.fixture.wait_for("quit");
        signal(&stop, libc::SIGTERM);
        Reply::from(stop.wait_with_output().unwrap()).error("CANCELED");
        // It is still in adb too.
        assert!(runs(&app) && runs(&endpoint));
        signal(&child, libc::SIGTERM);
        end(child);
    }

    #[test]
    fn says_how_an_app_ended() {
        let private = "SECRET1 droidsim: x";
        for (status, words, reason, message) in [
            (1, "", json!("crashed"), "The app crashed."),
            (3, "", json!("notResponding"), "The app stopped responding."),
            (
                2,
                "droidsim: no such profile",
                Value::Null,
                "no such profile",
            ),
            (9, "", Value::Null, "DroidSim ended with exit status: 9."),
        ] {
            let app = format!(
                "app() {{ echo '{private}'; echo '{private}' >&2; echo '{words}' >&2; echo '{private}' >&2; return {status}; }}"
            );
            let sim = Sim::new(&app, LISTS);
            let (exit, lines) = said(sim.command(&["open", "a.apk"]).output().unwrap());
            assert_eq!(exit, Some(1));
            assert_eq!(lines.len(), 2, "{lines:?}");
            let error = &lines[1]["error"];
            assert_eq!(error["code"], "DROIDSIM_FAILED");
            assert_eq!(error["message"], message);
            let details = &error["details"];
            assert_eq!(details["step"], "app");
            assert_eq!(details["reason"], reason);
            assert_eq!(details["exitCode"], status);
            assert!(!lines[1].to_string().contains("SECRET1"));
        }
    }

    #[test]
    fn an_app_can_say_as_much_as_it_likes() {
        let app = "app() { yes 'some private log' | head -c 3000000 >&2; echo >&2; echo 'droidsim: the end' >&2; return 2; }";
        let sim = Sim::new(app, LISTS);
        let (_, lines) = said(sim.command(&["open", "a.apk"]).output().unwrap());
        assert_eq!(lines[1]["error"]["message"], "the end");
    }

    #[test]
    fn an_app_is_open_only_once() {
        // DroidSim knows of it.
        let sim = Sim::window();
        sim.fixture.write("answers", "");
        let reply = sim.does(&["open", "a.apk"]);
        let details = &reply.error("DROIDSIM_ALREADY_OPEN")["details"];
        assert_eq!(details["instance"], sim.instance("phone"));
        assert_eq!(sim.calls(), Vec::<String>::new());

        // It is still starting, so DroidSim does not answer for it yet.
        let sim = Sim::window();
        let mut children: Vec<_> = (0..4)
            .map(|_| start(&mut sim.command(&["open", "a.apk"])))
            .collect();
        let give_up = Instant::now() + Duration::from_secs(20);
        let mut refused = 0;
        while refused < 3 {
            assert!(Instant::now() < give_up);
            std::thread::sleep(POLL);
            let ended = |child: &mut Child| child.try_wait().unwrap().is_some();
            for child in children.extract_if(.., ended) {
                let output = child.wait_with_output().unwrap();
                Reply::from(output).error("DROIDSIM_ALREADY_OPEN");
                refused += 1;
            }
        }
        sim.fixture.write("quit", "");
        let (_, lines) = said(end(children.remove(0)));
        assert_eq!(lines[1]["data"]["ended"], "closed");
        assert_eq!(sim.calls().len(), 2);
    }

    #[test]
    fn a_window_that_adb_does_not_list_still_works() {
        let broken = "echo 'droidsim adbd: port taken' >&2; exit 1";
        let sim = Sim::new(UNTIL_QUIT, broken);
        let mut child = start(&mut sim.command(&["open", "a.apk"]));
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut next = || one_object(format!("{}\n", lines.next().unwrap().unwrap()).as_bytes());
        assert_eq!(next()["event"], "started");
        let warning = next();
        assert_eq!(warning["event"], "warning");
        let error = &warning["error"];
        assert_eq!(error["details"]["step"], "adbd");
        let message = "adb does not list the window. port taken";
        assert_eq!(error["message"], message);
        assert!(sim.fixture.path("app-runs").exists());
        sim.fixture.write("quit", "");
        assert_eq!(next()["data"]["ended"], "closed");
        child.wait().unwrap();
    }

    #[test]
    fn a_window_is_named_after_its_file_if_the_app_cannot_be_read() {
        let sim = Sim::new("app() { return 0; }", LISTS);
        sim.fixture.write("aapt2-36.0.0", "exit 1");
        let name = format!("{}.v 1", sim.package);
        sim.fixture.write(&format!("{name}.apk"), "an app");
        let (_, lines) = said(
            sim.command(&["open", &format!("{name}.apk")])
                .output()
                .unwrap(),
        );
        let expected = format!("adbuddy-{}.v-1-phone", sim.package);
        assert_eq!(lines[0]["data"]["instance"], expected);

        // The Mac app names the SDK that it uses, with or without build tools.
        let file = format!("{name}.apk");
        fs::create_dir(sim.fixture.path("bare-sdk")).unwrap();
        let bare = sim.fixture.path("bare-sdk").display().to_string();
        let output = sim.command(&["open", &file, "--sdk", &bare]).output();
        let (_, lines) = said(output.unwrap());
        assert_eq!(lines[0]["data"]["instance"], expected);
        let gone = format!("{bare}/gone");
        sim.does(&["open", &file, "--sdk", &gone])
            .error("ANDROID_SDK_TOOL_MISSING");
    }

    #[test]
    fn starts_nothing_that_was_canceled_or_makes_no_sense() {
        let sim = Sim::window();
        let waits = "echo here >\"$folder/waiting\"; exec sleep 60";
        sim.fixture.write("aapt2-36.0.0", waits);
        let child = start(&mut sim.command(&["open", "a.apk"]));
        sim.fixture.wait_for("waiting");
        signal(&child, libc::SIGTERM);
        let output = child.wait_with_output().unwrap();
        Reply::from(output).error("CANCELED");

        sim.does(&["open", "none.apk"]).error("APK_INVALID");
        for args in [
            &["open", "a.apk", "--profile=-x"][..],
            &["open", "a.apk", "--profile= "],
            &["stop", "a b"],
            &["stop", "--", "-x"],
            &["stop", "../x"],
        ] {
            let reply = sim.does(args);
            assert_eq!(reply.exit, Some(2));
            assert_eq!(reply.json["error"]["code"], "USAGE");
        }
        assert_eq!(sim.fixture.lines("droidsim-calls"), Vec::<String>::new());
    }

    #[test]
    fn says_when_a_window_cannot_be_closed() {
        let sim = Sim::window();
        sim.fixture
            .write("droidsim", "echo 'droidsim ctl: refused' >&2; exit 1");
        let reply = sim.does(&["stop", "adbuddy-x"]);
        let error = reply.error("DROIDSIM_FAILED");
        assert_eq!(error["message"], "refused");
        assert_eq!(error["details"]["step"], "quit");
        assert_eq!(error["details"]["instance"], "adbuddy-x");
    }

    #[test]
    fn needs_droidsim() {
        // Without a pack, the Android CLI could begin a download.
        let sim = Sim::window();
        fs::remove_dir_all(sim.fixture.path(".android/cli/packs/1.2/apksim")).unwrap();
        for args in [&["profiles"][..], &["open", "a.apk"], &["stop", "x"]] {
            sim.does(args).error("DROIDSIM_NOT_SET_UP");
        }
        assert_eq!(sim.fixture.lines("droidsim-calls"), Vec::<String>::new());
        let able = |sim: &Sim| {
            let reply = Reply::from(sim.fixture.bare(&["capabilities"]).output().unwrap());
            reply.data()["droidsim"]["available"].clone()
        };
        assert_eq!(able(&sim), false);
        assert_eq!(able(&Sim::window()), true);
    }
}
