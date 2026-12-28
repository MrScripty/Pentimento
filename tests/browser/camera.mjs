// Observe the final pixels. UI state and successful shader compilation alone
// cannot detect a missing pass, an empty attachment or a stale camera.
import assert from 'node:assert/strict';

async function compare(page, before, after) {
    return page.evaluate(async images => {
        const [a, b] = await Promise.all(images.map(async bytes => {
            const image = new Image();
            image.src = 'data:image/png;base64,' + bytes;
            await image.decode();
            const canvas = document.createElement('canvas');
            canvas.width = image.width;
            canvas.height = image.height;
            const ctx = canvas.getContext('2d');
            ctx.drawImage(image, 0, 0);
            return ctx.getImageData(0, 0, image.width, image.height).data;
        }));
        let changed = 0, darker = 0, brighter = 0, error = 0;
        for (let i = 0; i < a.length; i += 4) {
            const dr = b[i] - a[i], dg = b[i+1] - a[i+1], db = b[i+2] - a[i+2];
            const difference = Math.max(Math.abs(dr), Math.abs(dg), Math.abs(db));
            error += difference;
            if (difference >= 5) ++changed;
            if (dr + dg + db < -12) ++darker;
            if (dr + dg + db > 12) ++brighter;
        }
        return {changed, darker, brighter, mean: 4 * error / a.length};
    }, [before, after].map(b => b.toString('base64')));
}

export async function exerciseCamera(page, bounceOnly = false) {
    const area = await page.evaluate(() => {
        const side = Math.floor(Math.min(innerWidth / 3, innerHeight / 2));
        return {width:side, height:side, x:Math.floor((innerWidth-side)/2), y:Math.floor((innerHeight-side)/2)};
    });
    const capture = async (name) => {
        await page.mouse.move(3, 3);
        await page.evaluate(async () => {
            for (let i=0; i<5; ++i) await new Promise(requestAnimationFrame);
        });
        const path = process.env.SCREENSHOT && process.env.SCREENSHOT + '.' + name + '.png';
        return page.screenshot({clip:area, path});
    };
    const button = name => page.getByRole('button', {name, exact:true});
    const check = name => page.getByRole('checkbox', {name, exact:true});
    const set = async (name, value) => {
        const number = page.getByRole('spinbutton', {name: name + ' value', exact:true});
        await number.fill(String(value));
        await number.press('Enter');
    };
    const baseline = await capture('baseline');
    const noise = await compare(page, baseline, await capture('noise'));
    console.log('Static frame noise', noise);
    assert.ok(noise.mean < 1);
    const difference = async name => {
        const stats = await compare(page, baseline, await capture(name));
        console.log(name, stats);
        assert.ok(stats.changed > noise.changed + 100, name + ' had no visible effect');
        return stats;
    };
    if (process.env.TEST_SUNS) {
        await exerciseSuns(page, button, check, capture, baseline);
        return;
    }
    if (process.env.TEST_PATTERNS) {
        await exercisePatterns(page, button, set, capture, baseline);
        return;
    }
    if (bounceOnly) {
        await exerciseBounce(page, check, set, capture, baseline, noise);
        return;
    }
    await check('Shade corners').click();
    await set('Thickness', 0.6);
    const corners = await difference('occlusion');
    assert.ok(corners.darker > corners.brighter + 100);
    await check('Shade corners').click();
    await check('Depth of field').click();
    await set('Aperture f/', 0.1);
    await button('Pick focus').click();
    await button('Click in the scene…').waitFor({timeout:15000});
    const x = area.x + Math.floor(area.width/2), y = area.y + Math.floor(area.height/2);
    await page.mouse.move(x, y);
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await page.mouse.click(x, y, {delay:250});
    await button('Pick focus').waitFor({timeout:15000});
    await set('Focus distance', 0.5);
    const blur = await difference('lens');
    assert.ok(blur.brighter > 100 && blur.darker > 100);
    await check('Depth of field').click();
    await button('Water and haze: None').click();
    await page.getByRole('option', {name:'Murky water'}).click();
    const water = await difference('water');
    assert.ok(water.mean > 10);
    await button('Water and haze: Murky water').click();
    await page.getByRole('option', {name:'None', exact:true}).click();
    const restored = await compare(page, baseline, await capture('clear'));
    console.log('Restored camera', restored);
    assert.ok(restored.mean <= noise.mean + 0.5);
    await exerciseBounce(page, check, set, capture, baseline, noise);
    await exercisePatterns(page, button, set, capture, baseline);
    await exerciseSuns(page, button, check, capture, baseline);
}

// A saved light grid is derived state. Compare actual pixels both before
// and after replacing the map, including a return to ordinary lighting.
async function exerciseBounce(page, check, set, capture, baseline, noise) {
    await page.evaluate(() => {
        window.__bounce = [];
        window.addEventListener('pentimento:bevy-to-ui', event => {
            const msg = JSON.parse(event.detail);
            if (msg.type === 'LookStateChanged') {
                const state = [msg.data.bounce_status, msg.data.bounce.strength, msg.data.bounce.resolution, msg.data.bounce.rays];
                const prior = window.__bounce.at(-1);
                if (String(prior) !== String(state)) {
                    console.log('Bounce', ...state);
                    window.__bounce.push(state);
                }
            }
            if (msg.type === 'Error') console.error(JSON.stringify(msg.data));
        });
    });
    const ready = async strength => {
        const started = performance.now();
        await page.waitForFunction(target => {
            const [state, value] = window.__bounce.at(-1) ?? [];
            return ['Unavailable', 'Failed'].includes(state) || (value === target && state === 'Ready');
        }, strength, {timeout:120000});
        const states = await page.evaluate(() => window.__bounce);
        console.log('Light grid', Math.round(performance.now() - started), 'ms', states);
        assert.deepEqual(states.at(-1), ['Ready', strength, 24, 96]);
    };
    const toggle = check('Bounced light');
    await toggle.click();
    await set('Grid resolution', 24);
    await set('Rays per probe', 96);
    await set('Bounce strength', 3.5);
    await ready(3.5);
    const strong = await capture('bounced');
    const change = await compare(page, baseline, strong);
    console.log('Bounced light', change);
    assert.ok(change.changed > noise.changed + 100, 'Light grid had no visible effect');
    await set('Bounce strength', 0);
    await ready(0);
    const sky = await capture('sky-only');
    const energy = await compare(page, sky, strong);
    console.log('Indirect contribution', energy);
    assert.ok(energy.brighter > energy.darker + 100, 'Surfaces did not reflect any visible light');
    await set('Bounce strength', 3.5);
    await ready(3.5);
    const restored = await compare(page, strong, await capture('strength-restored'));
    console.log('Restored strength', restored);
    assert.ok(restored.mean <= noise.mean + 0.5, 'Changing strength changed the underlying samples');
    await toggle.click();
    await page.waitForFunction(() => window.__bounce.at(-1)?.[0] === 'Off');
    const clear = await compare(page, baseline, await capture('unbound'));
    console.log('Removed light grid', clear);
    assert.ok(clear.mean < noise.mean + 0.5);
}

async function exercisePatterns(page, button, set, capture, baseline) {
    await button('Add light').click();
    await page.getByRole('menuitem', {name: 'Spot: a cone'}).click();
    await button('Pattern: Pattern: none').waitFor();
    await set('Intensity', 20000);
    const full = await capture('lit');
    const bright = await compare(page, baseline, full);
    console.log('Spot lamp', bright);
    assert.ok(bright.brighter > 500);
    // A real file chosen through the browser. An opaque black slide must
    // block the whole lamp, while its icon and the rest of the scene remain.
    const black = await page.evaluate(() => {
        const c = document.createElement('canvas');
        c.width = c.height = 16;
        c.getContext('2d').fillRect(0, 0, 16, 16);
        return c.toDataURL().split(',')[1];
    });
    const chooser = page.waitForEvent('filechooser');
    await button('Choose a picture…').click();
    await (await chooser).setFiles({name:'black.png', mimeType:'image/png', buffer:Buffer.from(black,'base64')});
    await button('Pattern: Pattern: black.png').waitFor();
    const blocked = await capture('blocked');
    const dark = await compare(page, full, blocked);
    console.log('Projected black', dark);
    assert.ok(dark.darker > 0.75*bright.brighter && dark.brighter < bright.brighter * 0.1);
    await button('Pattern: Pattern: black.png').click();
    await page.getByRole('option', {name:'Pattern: light under water'}).click();
    await button('Pattern: Pattern: light under water').waitFor();
    let water;
    const until = Date.now() + 90000;
    do {
        const image = await capture('net');
        water = await compare(page, full, image);
        if (water.darker > 500 && water.brighter > 500) break;
    } while (Date.now() < until);
    console.log('Projected water', water);
    assert.ok(water.darker > 500 && water.brighter > 500);
    await button('Pattern: Pattern: light under water').click();
    await page.getByRole('option', {name:'Pattern: none'}).click();
    await button('Pattern: Pattern: none').waitFor();
    const restored = await compare(page, full, await capture('unfiltered'));
    console.log('Removed projection', restored);
    assert.ok(restored.mean < 0.5);
    await button('Switch off Spot light').click();
    await button('Switch on Spot light').waitFor();
    const unlit = await compare(page, baseline, await capture('spot-disabled'));
    assert.ok(unlit.mean < 0.5, 'Switching off the spot changed the rest of the scene');
}

async function exerciseSuns(page, button, check, capture, baseline) {
    const add = async () => {
        await button('Add light').click();
        await page.getByRole('menuitem',{name:'Directional: parallel, like the sun'}).click();
        await button('Pattern: Pattern: none').waitFor();
    };
    await add();
    const deadline = Date.now() + 30000;
    let lit, contribution;
    do {
        lit = await capture('second-sun');
        contribution = await compare(page, baseline, lit);
    } while (!contribution.changed && Date.now() < deadline);
    console.log('Sky and directional light', contribution);
    assert.ok(contribution.brighter > 1000 && contribution.darker < 100);
    const shadow = check('Shadows');
    assert.ok(await shadow.isChecked());
    await shadow.click();
    const full = await capture('without-shadows');
    const cast = await compare(page, lit, full);
    console.log('Directional shadows', cast);
    assert.ok(cast.brighter > 250 && cast.darker < 25 && cast.brighter < contribution.brighter);
    await add();
    const third = await compare(page, full, await capture('third-sun'));
    console.log('Added another sun', third);
    assert.ok(third.brighter > 1000 && third.darker < 100);
    for (let i=0; i<2; ++i) {
        await button('Switch off Directional light').first().click();
        await button('Switch on Directional light').nth(i).waitFor();
    }
    const restored = await compare(page, baseline, await capture('sky-restored'));
    console.log('Switched off both suns', restored);
    assert.ok(restored.mean < 0.5);
}
