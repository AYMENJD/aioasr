---
title: Home
description: Fast, lightweight async speech to text for Python. 73 languages, live audio and subtitles, on your own machine, without a GPU or an API key.
template: home.html
---

<section class="hero" markdown="0">
<div class="hero-text">
<h1>Speech to text, in async Python.</h1>
<p>Fast, lightweight and private. It runs on your own machine, without a GPU, and one CPU core writes down a minute of speech in {{ minute }} seconds.</p>
<!-- home:install -->
<p class="actions"><a class="button" href="getting-started/quickstart/">Quickstart</a><a class="button quiet" href="guides/">Guides</a></p>
</div>
<!-- home:mark -->
</section>

<!-- home:stage -->

<section class="band" markdown="0">
<div class="words">
<h2>An hour of talk, before your coffee is ready.</h2>
<p>The engine has fast code for every processor, from a new laptop to a cheap server, and for ARM. It picks the best one by itself.</p>
<p>It needs about {{ memory }} MB of memory, loads in {{ load }} ms and keeps your event loop free.</p>
<p><a class="button small" href="guides/performance/">Performance</a></p>
</div>
<!-- home:race -->
</section>

<section class="band turned" markdown="0">
<!-- home:languages -->
<div class="words">
<h2>{{ languages }} languages, one argument.</h2>
<p>Name the language, and its model of 30 to 40 MB is downloaded once. It stays <a href="guides/models/">in your cache folder</a>, so the next run works offline.</p>
<p>Not sure which one it is? aioasr can <a href="guides/languages/#detect-the-language">listen for it first</a>.</p>
<p><a class="button small" href="guides/languages/">All languages</a></p>
</div>
</section>

<section class="board" markdown="0">
<!-- home:board -->
</section>
