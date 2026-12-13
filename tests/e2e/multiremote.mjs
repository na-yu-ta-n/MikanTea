import { spawn, execSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import assert from 'node:assert/strict';
import { multiRemote as multiremote } from 'webdriverio';

const BINARY_PATH = process.env.MIKAN_BINARY || 'D:\\nayu-cargo-target\\debug\\mikan-tea-party.exe';
const CARGO_BIN = path.join(os.homedir(), '.cargo', 'bin');
const TAURI_DRIVER = path.join(CARGO_BIN, 'tauri-driver.exe');

async function saveCardFromStartScreen(browser) {
  await (await browser.$('//button[contains(., "カード画像で渡す")]')).click();
  const img = await browser.$('//div[@role="dialog"]//img[@alt="プロフィールカード"]');
  await img.waitForDisplayed({ timeout: 15000 });
  await browser.waitUntil(
    async () => (await browser.execute((el) => el.complete && el.naturalWidth > 0, img)) === true,
    { timeout: 10000, timeoutMsg: 'Profile card preview image failed to render (broken image)' }
  );
  const downloads = path.join(os.homedir(), 'Downloads');
  const before = new Set(fs.readdirSync(downloads));
  await (await browser.$('//div[@role="dialog"]//button[contains(., "画像を保存")]')).click();
  let saved = null;
  for (let i = 0; i < 20 && !saved; i++) {
    await sleep(500);
    saved = fs.readdirSync(downloads).find((f) => !before.has(f) && /^MikanTea-.*\.png$/.test(f)) ?? null;
  }
  assert.ok(saved, 'Profile card PNG should be saved into the Downloads folder');
  await (await browser.$('//div[@role="dialog"]//button[@aria-label="close"]')).click();
  return path.join(downloads, saved);
}
function readCardInvite(png) {
  let off = 8;
  while (off + 12 <= png.length) {
    const len = png.readUInt32BE(off);
    const type = png.toString('ascii', off + 4, off + 8);
    if (type === 'tEXt') {
      const data = png.subarray(off + 8, off + 8 + len);
      const nul = data.indexOf(0);
      if (data.toString('utf8', 0, nul) === 'MikanTeaInvite') return data.toString('utf8', nul + 1);
    }
    if (type === 'IEND') break;
    off += 12 + len;
  }
  return null;
}

function stripPngTextChunks(png) {
  const chunks = [png.subarray(0, 8)];
  let off = 8;
  while (off + 12 <= png.length) {
    const len = png.readUInt32BE(off);
    const type = png.toString('ascii', off + 4, off + 8);
    if (type !== 'tEXt') {
      chunks.push(png.subarray(off, off + 12 + len));
    }
    if (type === 'IEND') break;
    off += 12 + len;
  }
  return Buffer.concat(chunks);
}

function makePng(w, h, pixel) {
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc = (buf) => {
    let c = 0xffffffff;
    for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type, data) => {
    const out = Buffer.alloc(12 + data.length);
    out.writeUInt32BE(data.length, 0);
    out.write(type, 4, 'ascii');
    data.copy(out, 8);
    out.writeUInt32BE(crc(out.subarray(4, 8 + data.length)), 8 + data.length);
    return out;
  };
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) {
    raw[y * (w * 3 + 1)] = 0;
    for (let x = 0; x < w; x++) {
      const [r, g, b] = pixel(x, y);
      raw.set([r & 255, g & 255, b & 255], y * (w * 3 + 1) + 1 + x * 3);
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', zlib.deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

function getClipboardText() {
  return execSync('powershell -NoProfile -Command "Get-Clipboard"', { encoding: 'utf8' }).trim();
}

function setClipboardText(text) {
  execSync('powershell -NoProfile -Command "Set-Clipboard -Value $input"', { input: text, encoding: 'utf8' });
}

async function copyInviteCode(browser) {
  const btn = await browser.$('//button[contains(., "招待コード") or contains(@aria-label, "招待コード") or contains(@title, "招待コード")]');
  await btn.waitForClickable({ timeout: 15000 });
  setClipboardText(' ');
  await btn.click();
  for (let i = 0; i < 20; i++) {
    await sleep(500);
    const text = getClipboardText();
    if (text.startsWith('mikan1:') && text.length > 100) {
      return text;
    }
  }
  throw new Error(`Timed out waiting for mikan1: invite code in clipboard (got: ${getClipboardText().slice(0, 40)})`);
}

function sha256File(filePath) {
  return crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
}

function enqueueDialogPath(queueFile, targetPath) {
  fs.writeFileSync(queueFile, `${targetPath}\n`, 'utf8');
}

function startTauriDriver(port, nativePort, dataDir, keyringSuffix, dialogQueuePath) {
  const env = {
    ...process.env,
    PATH: `${CARGO_BIN};${process.env.PATH || ''}`,
    MIKAN_DATA_DIR: dataDir,
    MIKAN_KEYRING_SUFFIX: keyringSuffix,
    MIKAN_E2E_DIALOG_QUEUE: dialogQueuePath,
  };
  const proc = spawn(TAURI_DRIVER, ['--port', String(port), '--native-port', String(nativePort)], {
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  proc.stdout.on('data', (d) => process.stdout.write(`[driver:${port}] ${d}`));
  proc.stderr.on('data', (d) => process.stderr.write(`[driver:${port} err] ${d}`));
  return proc;
}

async function completeOnboarding(browser, displayName) {
  await sleep(2000);
  const src = await browser.getPageSource();
  console.log(`[${displayName}] PageSource snippet:`, src.slice(0, 400).replace(/\s+/g, ' '));
  // 1. Language selection (if shown)
  const jaBtn = await browser.$('//button[contains(., "日本語")]');
  if (await jaBtn.isExisting() && await jaBtn.isDisplayed()) {
    await jaBtn.click();
  }

  // 2. Welcome step: click primary button
  const startBtn = await browser.$('//button[contains(., "はじめる") or contains(., "次へ") or contains(., "Get started")]');
  await startBtn.waitForDisplayed({ timeout: 10000 });
  await startBtn.click();

  // 3. Consent step(s): 3 cards, click the primary flex-1 button until profile input appears
  for (let i = 0; i < 6; i++) {
    const nameInput = await browser.$('input[maxlength="40"]');
    if (await nameInput.isExisting() && await nameInput.isDisplayed()) {
      break;
    }
    const nextBtn = await browser.$('//button[contains(@class, "flex-1") and not(@disabled)]');
    if (await nextBtn.isExisting() && await nextBtn.isDisplayed()) {
      await nextBtn.click();
    }
    await sleep(500);
  }

  // 4. Profile creation
  const nameInput = await browser.$('input[maxlength="40"]');
  await nameInput.waitForDisplayed({ timeout: 15000 });
  await nameInput.setValue(displayName);

  const completeBtn = await browser.$('//button[not(@disabled) and (contains(., "完了") or contains(., "はじめる") or contains(., "保存") or contains(., "次へ"))]');
  await completeBtn.waitForClickable({ timeout: 5000 });
  await completeBtn.click();

  // 5. Recovery / main screen transition (if recovery step appears, check checkbox if any and click primary button)
  await sleep(1000);
  const recCheckbox = await browser.$('input[type="checkbox"]');
  if (await recCheckbox.isExisting() && await recCheckbox.isDisplayed()) {
    if (!(await recCheckbox.isSelected())) {
      await recCheckbox.click();
    }
  }
  const skipOrDone = await browser.$('//button[not(@disabled) and (contains(., "はじめる") or contains(., "完了") or contains(., "スキップ") or contains(., "閉じる") or contains(., "次へ") or contains(., "確認"))] | //button[contains(@class, "flex-1") and not(@disabled)]');
  if (await skipOrDone.isExisting() && await skipOrDone.isDisplayed()) {
    await skipOrDone.click();
  }

  // Wait for sidebar (add friend button)
  const addFriendBtn = await browser.$('button[aria-label*="友だち"], button[title*="友だち"]');
  await addFriendBtn.waitForDisplayed({ timeout: 15000 });
}

async function run() {
  if (!fs.existsSync(BINARY_PATH)) {
    throw new Error(`Binary not found at ${BINARY_PATH}`);
  }

  const baseTmp = path.join(os.tmpdir(), `mikan_e2e_${Date.now()}`);
  const dirA = path.join(baseTmp, 'userA');
  const dirB = path.join(baseTmp, 'userB');
  const queueA = path.join(baseTmp, 'queueA.txt');
  const queueB = path.join(baseTmp, 'queueB.txt');
  const srcFilesDir = path.join(baseTmp, 'src_files');
  const bobSaveDir = path.join(baseTmp, 'bob_saved');
  fs.mkdirSync(dirA, { recursive: true });
  fs.mkdirSync(dirB, { recursive: true });
  fs.mkdirSync(srcFilesDir, { recursive: true });
  fs.mkdirSync(bobSaveDir, { recursive: true });

  console.log('Starting tauri-driver instances...');
  const driverA = startTauriDriver(4444, 4445, dirA, `e2e_a_${Date.now()}`, queueA);
  const driverB = startTauriDriver(4446, 4447, dirB, `e2e_b_${Date.now()}`, queueB);

  await sleep(2000);

  let browsers;
  try {
    console.log('Initializing WebdriverIO multiremote...');
    browsers = await multiremote({
      userA: {
        hostname: '127.0.0.1',
        port: 4444,
        logLevel: 'warn',
        strictSelectors: false,
        capabilities: {
          'tauri:options': {
            application: BINARY_PATH,
          },
        },
      },
      userB: {
        hostname: '127.0.0.1',
        port: 4446,
        logLevel: 'warn',
        strictSelectors: false,
        capabilities: {
          'tauri:options': {
            application: BINARY_PATH,
          },
        },
      },
    });

    const userA = browsers.getInstance('userA');
    const userB = browsers.getInstance('userB');

    console.log('Step 1: Completing onboarding for UserA and UserB...');
    await Promise.all([
      completeOnboarding(userA, 'Alice'),
      completeOnboarding(userB, 'Bob'),
    ]);
    console.log('Onboarding completed for both users.');

    console.log('Step 2: Alice and Bob each save their profile card image from the start screen...');
    const avatarFile = path.join(baseTmp, 'avatar.png');
    fs.writeFileSync(avatarFile, makePng(160, 160, (x, y) => [40 + x, 120 + (y >> 1), 200 - (x >> 1)]));
    await (await userA.$('button[title="プロフィールを編集"]')).click();
    const photoInput = await userA.$('//div[@role="dialog"]//input[@type="file"]');
    await userA.execute((el) => { el.style.display = 'block'; }, photoInput);
    await photoInput.addValue(avatarFile);
    const bioArea = await userA.$('//div[@role="dialog"]//textarea');
    await bioArea.setValue('ミカンと紅茶が好きです。プロフィールカードの表示確認用のやや長い自己紹介です。');
    await (await userA.$('//div[@role="dialog"]//button[contains(., "保存") and not(@disabled)]')).click();
    await sleep(800);

    // The real entry point for a first-time user: the "send as a card image" button on the start screen.
    await (await userA.$('//button[contains(., "カード画像で渡す")]')).click();
    const cardImg = await userA.$('//div[@role="dialog"]//img[@alt="プロフィールカード"]');
    await cardImg.waitForDisplayed({ timeout: 15000 });
    await userA.waitUntil(
      async () => (await userA.execute((el) => el.complete && el.naturalWidth > 0, cardImg)) === true,
      { timeout: 10000, timeoutMsg: 'Profile card preview image failed to render (broken image)' }
    );
    const shotDir = process.env.MIKAN_SHOT_DIR || path.join(os.tmpdir(), 'mikan-card-shots');
    fs.mkdirSync(shotDir, { recursive: true });
    await userA.saveScreenshot(path.join(shotDir, 'share-dialog.png'));

    const downloads = path.join(os.homedir(), 'Downloads');
    const before = new Set(fs.readdirSync(downloads));
    await (await userA.$('//div[@role="dialog"]//button[contains(., "画像を保存")]')).click();
    let savedCard = null;
    for (let i = 0; i < 20 && !savedCard; i++) {
      await sleep(500);
      savedCard = fs.readdirSync(downloads).find((f) => !before.has(f) && /^MikanTea-.*\.png$/.test(f)) ?? null;
    }
    assert.ok(savedCard, 'Profile card PNG should be saved into the Downloads folder');
    const savedPath = path.join(downloads, savedCard);
    fs.copyFileSync(savedPath, path.join(shotDir, 'saved-card.png'));
    const inviteCode = readCardInvite(fs.readFileSync(savedPath));
    assert.ok(inviteCode && inviteCode.startsWith('mikan1:'), 'Saved PNG must embed the invite code');
    await (await userA.$('//div[@role="dialog"]//button[@aria-label="close"]')).click();

    const bobCardPath = await saveCardFromStartScreen(userB);
    const inviteCodeB = readCardInvite(fs.readFileSync(bobCardPath));
    assert.ok(inviteCodeB && inviteCodeB.startsWith('mikan1:'), 'Bob card must embed his invite code');
    assert.notStrictEqual(inviteCode, inviteCodeB, 'UserA and UserB invite codes must be different');
    console.log(`Cards saved (${savedCard}, ${path.basename(bobCardPath)}); Alice code len=${inviteCode.length}, Bob code len=${inviteCodeB.length}.`);

    console.log('Step 3: Bob rejects a tampered code and an image without an invite code...');
    const addFriendBtnB = await userB.$('button[aria-label*="友だち"], button[title*="友だち"]');
    await addFriendBtnB.click();

    const inviteInputB = await userB.$('textarea, input[placeholder*="招待"], input[type="text"]');
    await inviteInputB.waitForDisplayed({ timeout: 5000 });

    const tamperedCode = inviteCode.slice(0, -1) + (inviteCode.endsWith('A') ? 'B' : 'A');
    await inviteInputB.setValue(tamperedCode);

    const submitAddBtnB = await userB.$('//div[@role="dialog"]//button[contains(., "追加") and not(@disabled)]');
    await submitAddBtnB.waitForClickable({ timeout: 5000 });
    await submitAddBtnB.click();
    const errorEl = await userB.$('//*[contains(@class, "text-danger") or contains(., "署名") or contains(., "無効") or contains(., "エラー")]');
    await errorEl.waitForDisplayed({ timeout: 5000 });
    console.log('Tampered invite code was rejected as expected.');

    const bobFile = await userB.$('//div[@role="dialog"]//input[@type="file"]');
    await userB.execute((el) => { el.style.display = 'block'; }, bobFile);
    const plainPng = path.join(baseTmp, 'plain.png');
    fs.writeFileSync(plainPng, makePng(8, 8, () => [255, 160, 0]));
    await bobFile.addValue(plainPng);
    await (await userB.$('//div[@role="dialog"]//*[contains(., "招待コードが入っていません")]')).waitForDisplayed({ timeout: 5000 });
    console.log('Image without an invite code was rejected with a clear message.');

    console.log('Step 4: Bob and Alice register each other ONLY from the card images...');
    setClipboardText('clipboard-is-NOT-an-invite-code'); // registration below must not depend on the clipboard
    const strippedPath = path.join(baseTmp, 'stripped-alice.png');
    fs.writeFileSync(strippedPath, stripPngTextChunks(fs.readFileSync(savedPath)));
    await bobFile.addValue(strippedPath);
    await (await userB.$('//div[@role="dialog"]//*[contains(., "読み込みました")]')).waitForDisplayed({ timeout: 5000 });
    // The loaded CARD IMAGE is shown; the raw invite-code text box is gone (so it can't be a paste-the-code registration).
    await (await userB.$('//div[@role="dialog"]//img[@alt="読み込んだカード画像"]')).waitForDisplayed({ timeout: 5000 });
    assert.strictEqual(await (await userB.$('//div[@role="dialog"]//textarea')).isExisting(), false, 'No code text box while a card image is loaded');
    await sleep(500);
    await userB.saveScreenshot(path.join(shotDir, 'add-dialog-with-card.png'));
    await (await userB.$('//div[@role="dialog"]//button[contains(., "追加する") and not(@disabled)]')).click();
    await (await userB.$('//*[contains(., "Alice さんを追加しました")]')).waitForDisplayed({ timeout: 8000 });
    fs.rmSync(savedPath, { force: true });
    console.log('Bob added Alice from the card image (shown as "Alice" with the photo-card flow).');

    await (await userA.$('button[aria-label*="友だち"], button[title*="友だち"]')).click();
    const aliceFile = await userA.$('//div[@role="dialog"]//input[@type="file"]');
    await userA.execute((el) => { el.style.display = 'block'; }, aliceFile);
    await aliceFile.addValue(bobCardPath);
    await (await userA.$('//div[@role="dialog"]//*[contains(., "読み込みました")]')).waitForDisplayed({ timeout: 5000 });
    await (await userA.$('//div[@role="dialog"]//img[@alt="読み込んだカード画像"]')).waitForDisplayed({ timeout: 5000 });
    assert.strictEqual(await (await userA.$('//div[@role="dialog"]//textarea')).isExisting(), false, 'No code text box while a card image is loaded');
    await (await userA.$('//div[@role="dialog"]//button[contains(., "追加する") and not(@disabled)]')).click();
    await (await userA.$('//*[contains(., "Bob さんを追加しました")]')).waitForDisplayed({ timeout: 8000 });
    fs.rmSync(bobCardPath, { force: true });
    console.log('Alice added Bob from his card image. (No invite-code text / clipboard was used for registration.)');

    console.log('Step 5: Waiting for QUIC connection and Online status on both sides...');
    try {
      const onlineA = await userA.$('//*[@title="オンライン" or contains(., "オンライン")]');
      const onlineB = await userB.$('//*[@title="オンライン" or contains(., "オンライン")]');
      await Promise.all([
        onlineA.waitForDisplayed({ timeout: 30000 }),
        onlineB.waitForDisplayed({ timeout: 30000 }),
      ]);
    } catch (e) {
      const textA = await userA.$('body').getText().catch(() => '');
      const textB = await userB.$('body').getText().catch(() => '');
      console.log('[Debug UserA body]:', textA.replace(/\s+/g, ' ').slice(0, 300));
      console.log('[Debug UserB body]:', textB.replace(/\s+/g, ' ').slice(0, 300));
      throw e;
    }
    console.log('Both UserA and UserB show Online!');

    console.log('Step 6: Sending message from UserA to UserB...');
    // Select peer in UserA if not already selected
    const peerItemA = await userA.$('//*[contains(., "Bob")]');
    if (await peerItemA.isExisting()) {
      await peerItemA.click();
    }

    const msgInputA = await userA.$('textarea, input[placeholder*="メッセージ"]');
    await msgInputA.waitForDisplayed({ timeout: 5000 });
    const testMsgA = `Hello from Alice ${Date.now()}`;
    await msgInputA.setValue(testMsgA);
    await userA.keys('Enter');

    const receivedOnB = await userB.$(`//*[contains(., "${testMsgA}")]`);
    await receivedOnB.waitForDisplayed({ timeout: 10000 });
    console.log('UserB received message from UserA!');

    console.log('Step 7: Sending reply from UserB to UserA...');
    const peerItemB = await userB.$('//*[contains(., "Alice")]');
    if (await peerItemB.isExisting()) {
      await peerItemB.click();
    }
    const msgInputB = await userB.$('textarea, input[placeholder*="メッセージ"]');
    await msgInputB.waitForDisplayed({ timeout: 5000 });
    const testMsgB = `Hello from Bob ${Date.now()}`;
    await msgInputB.setValue(testMsgB);
    await userB.keys('Enter');

    const receivedOnA = await userA.$(`//*[contains(., "${testMsgB}")]`);
    await receivedOnA.waitForDisplayed({ timeout: 10000 });
    console.log('UserA received reply from UserB!');

    console.log('Step 8: Verifying 4-emoji safety numbers match on both sides...');
    const headerA = await userA.$('button[title="プロフィールを見る"]');
    await headerA.click();
    const emojiElA = await userA.$('//*[@aria-label="verification emojis"]');
    await emojiElA.waitForDisplayed({ timeout: 5000 });
    await sleep(400);
    const emojisA = (await emojiElA.getText()).trim();
    const closeBtnA = await userA.$('//div[@role="dialog"]//button[@aria-label="close"]');
    await closeBtnA.click();

    const headerB = await userB.$('button[title="プロフィールを見る"]');
    await headerB.click();
    const emojiElB = await userB.$('//*[@aria-label="verification emojis"]');
    await emojiElB.waitForDisplayed({ timeout: 5000 });
    await sleep(400);
    const emojisB = (await emojiElB.getText()).trim();
    const closeBtnB = await userB.$('//div[@role="dialog"]//button[@aria-label="close"]');
    await closeBtnB.click();

    assert.ok(emojisA.length > 0 && emojisA !== '…', 'Safety emojis must be loaded');
    assert.strictEqual(emojisA.split(/\s+/).length, 4, `Expected 4 safety emojis, got: ${emojisA}`);
    assert.strictEqual(emojisA, emojisB, 'Safety emojis must match on Alice and Bob');
    console.log(`Safety emojis verified on both sides: ${emojisA}`);

    console.log('Step 9: Testing 2-phase file transfer (OFFER -> pre-accept check -> ACCEPT -> SHA-256 verify)...');
    const testFileName = 'hello_mikan.bin';
    const testFilePath = path.join(srcFilesDir, testFileName);
    fs.writeFileSync(testFilePath, crypto.randomBytes(256 * 1024));
    const expectedSha256 = sha256File(testFilePath);

    enqueueDialogPath(queueA, testFilePath);
    const attachA = await userA.$('button[aria-label="ファイルを送る"]');
    await attachA.click();
    const pickFileA = await userA.$('//button[contains(., "ファイルを選ぶ")]');
    await pickFileA.waitForClickable({ timeout: 5000 });
    await pickFileA.click();

    // Wait for OFFER card on Bob's timeline
    const bobOfferCard = await userB.$(`//*[contains(., "${testFileName}")]`);
    await bobOfferCard.waitForDisplayed({ timeout: 15000 });
    const acceptBtnB = await userB.$('//button[contains(., "承認して保存")]');
    await acceptBtnB.waitForDisplayed({ timeout: 10000 });

    // (a) Before Bob clicks Accept, zero bytes are written to Bob's destination
    const bobReceivedFile = path.join(bobSaveDir, testFileName);
    assert.strictEqual(fs.existsSync(bobReceivedFile), false, 'File must NOT exist before Bob accepts');

    // (b) Bob accepts and saves into bobSaveDir
    enqueueDialogPath(queueB, bobSaveDir);
    await acceptBtnB.click();

    const bobDone = await userB.$('//p[contains(., "完了")]');
    const aliceDone = await userA.$('//p[contains(., "完了")]');
    await Promise.all([
      bobDone.waitForDisplayed({ timeout: 20000 }),
      aliceDone.waitForDisplayed({ timeout: 20000 }),
    ]);

    assert.strictEqual(fs.existsSync(bobReceivedFile), true, 'Received file must exist after Accept');
    assert.strictEqual(sha256File(bobReceivedFile), expectedSha256, 'SHA-256 hash must match source file');
    console.log('2-phase file transfer verified (pre-accept absent + post-accept SHA-256 match)!');

    console.log('Step 10: Testing double-extension warning & Reject cancellation...');
    const dangerName = 'invoice.pdf.exe';
    const dangerPath = path.join(srcFilesDir, dangerName);
    fs.writeFileSync(dangerPath, Buffer.from('MZ-test-payload'));

    enqueueDialogPath(queueA, dangerPath);
    await (await userA.$('button[aria-label="ファイルを送る"]')).click();
    const pickFileA2 = await userA.$('//button[contains(., "ファイルを選ぶ")]');
    await pickFileA2.waitForClickable({ timeout: 5000 });
    await pickFileA2.click();

    const warnBadgeB = await userB.$('//div[contains(@class, "text-danger") and contains(., "拡張子が二重")]');
    await warnBadgeB.waitForDisplayed({ timeout: 15000 });
    const rejectBtnB = await userB.$('//button[contains(., "拒否")]');
    await rejectBtnB.waitForClickable({ timeout: 5000 });
    await rejectBtnB.click();

    const rejectedOnB = await userB.$('//p[contains(., "拒否しました")]');
    const rejectedOnA = await userA.$('//p[contains(., "拒否しました")]');
    await Promise.all([
      rejectedOnB.waitForDisplayed({ timeout: 15000 }),
      rejectedOnA.waitForDisplayed({ timeout: 15000 }),
    ]);
    assert.strictEqual(fs.existsSync(path.join(bobSaveDir, dangerName)), false, 'Rejected file must not be saved');
    console.log('Double-extension warning & transfer rejection verified!');

    console.log('Step 11: Testing on-the-fly TAR folder streaming transfer...');
    const folderName = 'tea_folder';
    const folderPath = path.join(srcFilesDir, folderName);
    fs.mkdirSync(path.join(folderPath, 'sub'), { recursive: true });
    fs.writeFileSync(path.join(folderPath, 'a.txt'), 'first leaf\n', 'utf8');
    fs.writeFileSync(path.join(folderPath, 'sub', 'note.txt'), 'nested tea party\n', 'utf8');

    enqueueDialogPath(queueA, folderPath);
    await (await userA.$('button[aria-label="ファイルを送る"]')).click();
    const pickFolderA = await userA.$('//button[contains(., "フォルダを選ぶ")]');
    await pickFolderA.waitForClickable({ timeout: 5000 });
    await pickFolderA.click();

    const bobFolderCard = await userB.$(`//*[contains(., "${folderName}")]`);
    await bobFolderCard.waitForDisplayed({ timeout: 15000 });
    const acceptFolderB = await userB.$('//button[contains(., "承認して保存")]');
    await acceptFolderB.waitForClickable({ timeout: 10000 });

    enqueueDialogPath(queueB, bobSaveDir);
    await acceptFolderB.click();

    await userB.waitUntil(
      async () =>
        fs.existsSync(path.join(bobSaveDir, folderName, 'a.txt')) &&
        fs.existsSync(path.join(bobSaveDir, folderName, 'sub', 'note.txt')),
      { timeout: 20000, timeoutMsg: 'Timed out waiting for extracted TAR folder files' }
    );
    assert.strictEqual(fs.readFileSync(path.join(bobSaveDir, folderName, 'a.txt'), 'utf8'), 'first leaf\n');
    assert.strictEqual(
      fs.readFileSync(path.join(bobSaveDir, folderName, 'sub', 'note.txt'), 'utf8'),
      'nested tea party\n'
    );
    console.log('On-the-fly TAR folder streaming transfer verified!');

    console.log('Step 12: Verifying custom Nostr relay configuration in Settings...');
    const settingsBtnA = await userA.$('button[aria-label="設定"], button[title="設定"]');
    await settingsBtnA.waitForClickable({ timeout: 5000 });
    await settingsBtnA.click();
    const relayInput = await userA.$('input[placeholder="wss://relay.example.com"]');
    await relayInput.waitForDisplayed({ timeout: 5000 });
    const customRelay = 'wss://relay.internal.example';
    await relayInput.setValue(customRelay);
    const addRelayBtn = await userA.$('//div[@role="dialog"]//button[contains(., "追加") and not(@disabled)]');
    await addRelayBtn.waitForClickable({ timeout: 5000 });
    await addRelayBtn.click();
    const addedRelayItem = await userA.$(`//div[@role="dialog"]//*[contains(., "${customRelay}")]`);
    await addedRelayItem.waitForDisplayed({ timeout: 5000 });
    const closeSettingsA = await userA.$('//div[@role="dialog"]//button[@aria-label="close"]');
    await closeSettingsA.click();
    console.log('Custom Nostr relay added and persisted in Settings!');

    console.log('Step 13: Verifying /clear command wipes local chat history...');
    const chatBoxA = await userA.$('textarea, input[placeholder*="メッセージ"]');
    await chatBoxA.waitForDisplayed({ timeout: 5000 });
    await chatBoxA.setValue('/clear');
    await userA.keys('Enter');
    const clearedCheck = await userA.$(`//div[contains(@class, "selectable")]//*[contains(., "${testMsgA}")]`);
    await clearedCheck.waitForExist({ reverse: true, timeout: 5000 });
    console.log('/clear local chat history wipe verified!');


    console.log('ALL E2E MULTIREMOTE TESTS PASSED!');
  } finally {
    if (browsers) {
      await browsers.deleteSession().catch(() => {});
    }
    driverA.kill();
    driverB.kill();
    fs.rmSync(baseTmp, { recursive: true, force: true });
  }
}

run().catch((err) => {
  console.error('E2E Test Failed:', err);
  process.exit(1);
});
