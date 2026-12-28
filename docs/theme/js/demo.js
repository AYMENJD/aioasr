{
  const make = (tag, className, text) => {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  };

  document.querySelector(".install-copy").addEventListener("click", async ({ currentTarget: button }) => {
    try {
      await navigator.clipboard.writeText(button.dataset.copy);
      button.textContent = "Copied";
    } catch {
      button.textContent = "Copy failed";
    }
    setTimeout(() => (button.textContent = "Copy"), 1500);
  });

  // The stage: one clip, shown as live text, as timed words and as subtitles

  const stage = document.querySelector(".stage");
  const demo = JSON.parse(stage.querySelector(".demo-data").textContent);
  const audio = stage.querySelector("audio");
  const text = stage.querySelector(".deck-text");
  const wave = stage.querySelector(".wave");
  const bars = Array.from(wave.children);
  const play = stage.querySelector(".play");
  const mark = document.querySelector(".hero .mark");
  const head = mark.querySelector(".head");
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const cues = demo.srt.trim().split("\n\n").map((source) => {
    const seconds = (time) => time.split(/[:,]/).reduce((sum, part, i) => sum + part * [3600, 60, 1, 0.001][i], 0);
    const [start, end] = source.split("\n")[1].split(" --> ").map(seconds);
    return { source, start, end };
  });
  let scene = "live";
  let shown;

  // The lines of the programs that run at each moment
  const lines = {
    live: (now, event) => (!event ? [8] : event[1] === "partial" ? [9, 10] : [11, 12]),
    words: (now) => (now ? [10, 11] : []),
    subtitles: (now) => (now ? [10] : []),
  };

  const point = (numbers) => {
    for (const line of stage.querySelectorAll(`#stage-${scene} .ln`)) {
      line.classList.toggle("on", numbers.includes(+line.dataset.n));
    }
  };

  const views = {
    live(now) {
      const past = demo.live.filter(([at]) => at <= now);
      const last = past.at(-1);
      const state = last ?? (now ? "listening" : "idle");
      if (shown === state) return;
      const before = shown?.[1] === "partial" ? shown[2].split(" ") : [];
      shown = state;
      text.replaceChildren();
      for (const [, kind, words] of past) if (kind === "final") text.append(`${words} `);
      if (last?.[1] === "partial") {
        const open = text.appendChild(make("span", "open"));
        const words = last[2].split(" ");
        words.forEach((word, i) => open.append(word === before[i] ? word : make("span", "new", word), i < words.length - 1 ? " " : ""));
      }
      if (!last) text.append(make("span", "open", now ? "Listening" : "Press play. The text comes while the clip runs, and corrects itself."));
      text.scrollTop = text.scrollHeight;
      point(now ? lines.live(now, last) : []);
    },
    words(now) {
      if (shown !== "words") {
        shown = "words";
        text.replaceChildren(
          ...demo.words.flatMap(([word, start]) => {
            const button = make("button", "word", word);
            button.type = "button";
            button.title = `${start.toFixed(2)} s`;
            button.addEventListener("click", () => {
              seek(start);
              audio.play();
            });
            return [button, " "];
          }),
        );
      }
      demo.words.forEach(([, start], i) => {
        const next = demo.words[i + 1]?.[1] ?? demo.duration;
        text.children[i].classList.toggle("on", now > 0 && now >= start && now < next);
      });
      point(lines.words(now));
    },
    subtitles(now) {
      if (shown !== "subtitles") {
        shown = "subtitles";
        const file = make("pre");
        file.append(...cues.map(({ source }) => make("span", "", source)));
        text.replaceChildren(file);
      }
      cues.forEach(({ start, end }, i) => text.firstChild.children[i].classList.toggle("on", now >= start && now < end));
      point(lines.subtitles(now));
    },
  };

  const draw = () => {
    const now = audio.currentTime;
    const done = (now / demo.duration) * bars.length;
    bars.forEach((bar, i) => bar.classList.toggle("done", i < done));
    wave.setAttribute("aria-valuenow", now.toFixed(1));
    stage.querySelector(".deck-time b").textContent = Math.min(now, demo.duration).toFixed(1);
    views[scene](audio.ended ? demo.duration : now);
    // The pilot nods to the same clip
    const level = demo.peaks[Math.min(Math.floor(done), bars.length - 1)] ?? 0;
    head.style.transform = audio.paused || still.matches ? "" : `translateY(${7 * level}px) rotate(${3 * level}deg)`;
  };
  const run = () => {
    draw();
    if (!audio.paused) requestAnimationFrame(run);
  };
  const seek = (time) => {
    audio.currentTime = Math.min(Math.max(time, 0), demo.duration);
    draw();
  };

  play.addEventListener("click", () => {
    if (audio.paused) {
      audio.play().catch(() => (stage.querySelector(".deck-state span + span").textContent = "The clip could not load"));
    } else {
      audio.pause();
    }
  });
  for (const type of ["play", "pause", "ended"]) {
    audio.addEventListener(type, () => {
      const playing = !audio.paused;
      stage.classList.toggle("playing", playing);
      mark.classList.toggle("idle", !playing);
      play.setAttribute("aria-pressed", playing);
      play.querySelector("span").textContent = playing ? "Pause" : audio.ended ? "Play it again" : "Play the clip";
      run();
    });
  }
  audio.addEventListener("seeked", draw);
  const at = ({ clientX }) => {
    const box = wave.getBoundingClientRect();
    seek(((clientX - box.left) / box.width) * demo.duration);
  };
  wave.addEventListener("pointerdown", (event) => {
    wave.setPointerCapture(event.pointerId);
    at(event);
  });
  wave.addEventListener("pointermove", (event) => event.buttons && at(event));
  wave.addEventListener("keydown", (event) => {
    const step = { ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1 }[event.key];
    if (!step) return;
    event.preventDefault();
    seek(audio.currentTime + step);
  });
  stage.addEventListener("tab", ({ detail }) => {
    scene = detail;
    shown = undefined;
    stage.querySelector(".deck-state span + span").textContent = stage.querySelector(`#stage-tab-${scene}`).dataset.state;
    draw();
  });
  mark.classList.add("idle");
  draw();

  // How long a recording takes

  const race = document.querySelector(".race");
  const spoken = (seconds) =>
    seconds < 10
      ? `${seconds.toFixed(1)} s`
      : seconds < 90
        ? `${seconds.toFixed(0)} s`
        : `${Math.floor(seconds / 60)} min ${Math.floor(seconds % 60)} s`;
  race.addEventListener("change", ({ target }) => {
    const seconds = +target.value;
    race.querySelector(".race-title b").textContent =
      seconds < 60 ? `${seconds} seconds` : seconds < 3600 ? `${seconds / 60} minutes` : seconds === 3600 ? "1 hour" : `${seconds / 3600} hours`;
    for (const row of race.querySelectorAll("li")) row.querySelector("b").textContent = spoken(seconds / row.dataset.speed);
  });
  race.classList.add("wait");
  new IntersectionObserver(
    ([entry], observer) => {
      if (!entry.isIntersecting) return;
      observer.disconnect();
      race.classList.remove("wait");
    },
    { threshold: 0.4 },
  ).observe(race);

  // Languages: type one, or press one

  const editor = document.querySelector(".editor");
  const field = editor.querySelector("input");
  const about = editor.querySelector(".complete-doc");
  const known = JSON.parse(editor.querySelector("script").textContent);
  const buttons = Array.from(editor.querySelectorAll(".complete button"));
  const pick = () => {
    const query = field.value.trim().toLowerCase();
    const exact = known.find(([code, name]) => code === query || name.toLowerCase() === query);
    buttons.forEach((button, i) => {
      const [code, name] = known[i];
      button.parentElement.classList.toggle("on", known[i] === exact);
      button.parentElement.hidden = !exact && !code.startsWith(query) && !name.toLowerCase().startsWith(query);
    });
    if (exact) {
      const [code, name, model, size] = exact;
      const others = known.filter((other) => other[2] === model && other[0] !== code).map((other) => other[1]);
      const list = others.length > 1 ? `${others.slice(0, -1).join(", ")} and ${others.at(-1)}` : others[0];
      about.textContent = `${name} downloads ${size} MB, once.${others.length ? ` The same model knows ${list}.` : ""}`;
    } else {
      about.textContent = buttons.some((button) => !button.parentElement.hidden) ? "Keep typing, or press one." : "This language has no model yet.";
    }
  };
  field.addEventListener("input", pick);
  field.addEventListener("focus", () => field.select());
  for (const button of buttons) {
    button.addEventListener("click", () => {
      field.value = button.dataset.code;
      pick();
    });
  }
  pick();
}
