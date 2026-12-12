// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors
//
// Chrome on Windows and macOS unloads background tabs when the machine runs
// short of memory; Chrome on Linux has nothing that does (its urgent
// discarding is built for every desktop but Linux). In a Docker VM shared by
// several environments the kernel then kills page processes instead, and the
// tabs show "Aw, Snap!" with error code 9 (SIGKILL). This does what Chrome
// does elsewhere: below the low mark, the background tab used longest ago is
// unloaded, one at a time, and reloads when it is clicked.
//
// The figures are the Docker VM's (chrome.system.memory reads /proc/meminfo,
// which a container shares with the VM), so every environment on it sees
// the same shortage and gives back its own background tabs.

const CHECK_MS = 2000;
const AFTER_DISCARD_MS = 1500;
const LOW_FRACTION = 0.12;
const LOW_FLOOR = 512 * 2 ** 20;

let running = false;

function low(info) {
  return info.availableCapacity < Math.max(info.capacity * LOW_FRACTION, LOW_FLOOR);
}

async function discardOne() {
  const tabs = await chrome.tabs.query({ active: false, discarded: false, autoDiscardable: true });
  const candidates = tabs
    .filter((t) => !t.audible && !t.pinned && t.status === 'complete' && /^https?:/.test(t.url || ''))
    .sort((a, b) => (a.lastAccessed || 0) - (b.lastAccessed || 0));
  for (const t of candidates) {
    try {
      await chrome.tabs.discard(t.id);
      console.log(`unloaded ${t.url} (memory low)`);
      return true;
    } catch (e) {
      // Closed meanwhile, or Chrome will not discard it: the next one.
    }
  }
  return false;
}

async function tick() {
  let wait = CHECK_MS;
  try {
    const info = await chrome.system.memory.getInfo();
    if (low(info) && (await discardOne())) wait = AFTER_DISCARD_MS;
  } catch (e) {
    console.warn('memory guard:', e);
  }
  // Each call into the extension API keeps the service worker alive, so the
  // loop runs as long as the browser does; the alarm restarts it if Chrome
  // stopped the worker anyway.
  setTimeout(tick, wait);
}

function start() {
  if (running) return;
  running = true;
  tick();
}

chrome.alarms.create('guard', { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener(start);
chrome.runtime.onStartup.addListener(start);
chrome.runtime.onInstalled.addListener(start);
// Tab activity wakes the worker if Chrome stopped it, and is when memory
// use is about to grow anyway.
chrome.tabs.onCreated.addListener(start);
chrome.tabs.onActivated.addListener(start);
start();
