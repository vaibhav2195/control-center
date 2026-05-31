// ============================================================
// Control Center — Main Application Logic
// ============================================================

const { invoke } = window.__TAURI__.core;

// ==================== State ====================
const state = {
    brightness: 5,
    lastColor: { r: 0, g: 255, b: 255 },
    currentPreset: null,
};

// Color presets
const presets = [
    { name: 'Red', r: 255, g: 0, b: 0 },
    { name: 'Green', r: 0, g: 255, b: 0 },
    { name: 'Blue', r: 0, g: 0, b: 255 },
    { name: 'Cyan', r: 0, g: 255, b: 255 },
    { name: 'Magenta', r: 255, g: 0, b: 255 },
    { name: 'Yellow', r: 255, g: 255, b: 0 },
    { name: 'Orange', r: 255, g: 165, b: 0 },
    { name: 'Purple', r: 160, g: 0, b: 255 },
    { name: 'Pink', r: 255, g: 105, b: 180 },
    { name: 'Lime', r: 128, g: 255, b: 0 },
    { name: 'Sky Blue', r: 0, g: 191, b: 255 },
    { name: 'White', r: 255, g: 255, b: 255 },
];

// ==================== Init ====================
document.addEventListener('DOMContentLoaded', () => {
    initNavigation();
    initPower();
    initBrightness();
    initPresets();
    initRainbow();
    initFans();
    initPowerProfiles();
    loadDeviceInfo();

    // Add SVG gradient for fan gauges
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.style.position = 'absolute';
    svg.style.width = '0';
    svg.style.height = '0';
    svg.innerHTML = `<defs><linearGradient id="gauge-gradient" x1="0%" y1="0%" x2="100%" y2="0%">
        <stop offset="0%" style="stop-color:#6366f1"/><stop offset="100%" style="stop-color:#a855f7"/>
    </linearGradient></defs>`;
    document.body.appendChild(svg);
});

// ==================== Navigation ====================
function initNavigation() {
    document.querySelectorAll('.nav-item').forEach(btn => {
        btn.addEventListener('click', () => {
            const tab = btn.dataset.tab;
            document.querySelectorAll('.nav-item').forEach(b => b.classList.remove('active'));
            btn.classList.add('active');
            document.querySelectorAll('.tab-panel').forEach(p => p.classList.remove('active'));
            document.getElementById(`tab-${tab}`).classList.add('active');

            // Start fan polling when fan tab is active
            if (tab === 'fans') startFanPolling();
            else stopFanPolling();
        });
    });
}

// ==================== Backlight Helper ====================
async function applyKeyboardColor() {
    try {
        if (state.brightness === 0) {
            await invoke('kbd_set_color', { r: 0, g: 0, b: 0, zone: '0xF0' });
            await invoke('kbd_set_brightness', { level: 0 }); // update EC state register
            updateColorDot(0, 0, 0);
            return;
        }

        const factor = state.brightness / 5.0;
        const scaledR = Math.round(state.lastColor.r * factor);
        const scaledG = Math.round(state.lastColor.g * factor);
        const scaledB = Math.round(state.lastColor.b * factor);

        await invoke('kbd_set_color', { r: scaledR, g: scaledG, b: scaledB, zone: '0xF0' });
        await invoke('kbd_set_brightness', { level: state.brightness }); // update EC state register
        updateColorDot(state.lastColor.r, state.lastColor.g, state.lastColor.b);
    } catch (e) {
        showToast('✗ ' + e, true);
    }
}

function updateColorDot(r, g, b) {
    const dot = document.getElementById('color-dot');
    if (!dot) return;
    const factor = state.brightness / 5.0;
    const displayR = Math.round(r * factor);
    const displayG = Math.round(g * factor);
    const displayB = Math.round(b * factor);
    dot.style.background = `rgb(${displayR},${displayG},${displayB})`;
    dot.style.boxShadow = `0 0 12px rgba(${displayR},${displayG},${displayB},0.6)`;
}

// ==================== Power ====================
function initPower() {
    document.getElementById('btn-on').addEventListener('click', async () => {
        stopRainbowEffect();
        state.brightness = 5;
        updateBrightnessUI();
        await applyKeyboardColor();
        showToast('✓ Keyboard ON');
    });

    document.getElementById('btn-off').addEventListener('click', async () => {
        stopRainbowEffect();
        state.brightness = 0;
        updateBrightnessUI();
        await applyKeyboardColor();
        showToast('✓ Keyboard OFF');
    });
}

// ==================== Brightness ====================
function initBrightness() {
    const slider = document.getElementById('brightness-slider');
    slider.addEventListener('input', () => {
        document.getElementById('brightness-value').textContent = slider.value;
        // Optional: real-time preview of the color dot brightness
        const level = parseInt(slider.value);
        const tempBrightness = state.brightness;
        state.brightness = level;
        updateColorDot(state.lastColor.r, state.lastColor.g, state.lastColor.b);
        state.brightness = tempBrightness;
        
        // Fix slider UI fill
        const percent = (level / 5) * 100;
        slider.style.background = `linear-gradient(90deg, rgba(124,92,252,0.6) ${percent}%, rgba(124,92,252,0.15) ${percent}%)`;
        updateSliderTicks(level);
    });
    slider.addEventListener('change', async () => {
        const level = parseInt(slider.value);
        state.brightness = level;
        await applyKeyboardColor();
        showToast(`✓ Brightness: ${level}`);
    });

    // Handle tick mark clicks
    document.querySelectorAll('#brightness-marks .mark').forEach(m => {
        m.addEventListener('click', async () => {
            const val = parseInt(m.dataset.val);
            state.brightness = val;
            updateBrightnessUI();
            await applyKeyboardColor();
            showToast(`✓ Brightness: ${val}`);
        });
    });
}

function updateSliderTicks(val) {
    document.querySelectorAll('#brightness-marks .mark').forEach(m => {
        const markVal = parseInt(m.dataset.val);
        if (markVal <= val) {
            m.classList.add('active');
        } else {
            m.classList.remove('active');
        }
    });
}

function updateBrightnessUI() {
    const slider = document.getElementById('brightness-slider');
    slider.value = state.brightness;
    document.getElementById('brightness-value').textContent = state.brightness;
    
    // Fix slider UI fill
    const percent = (state.brightness / 5) * 100;
    slider.style.background = `linear-gradient(90deg, rgba(124,92,252,0.6) ${percent}%, rgba(124,92,252,0.15) ${percent}%)`;
    updateSliderTicks(state.brightness);
}

// ==================== Presets ====================
function initPresets() {
    const grid = document.getElementById('presets-grid');
    presets.forEach((p, idx) => {
        const color = `rgb(${p.r},${p.g},${p.b})`;
        const glow = `rgba(${p.r},${p.g},${p.b},0.4)`;

        const btn = document.createElement('button');
        btn.className = 'preset-btn';
        btn.dataset.index = idx;
        btn.style.setProperty('--preset-glow', glow);
        btn.innerHTML = `
            <div class="preset-swatch" style="background:${color};box-shadow:0 0 12px ${glow}"></div>
            <span class="preset-name">${p.name}</span>
        `;
        btn.addEventListener('click', () => applyPreset(idx, btn));
        grid.appendChild(btn);
    });
}

async function applyPreset(idx, btn) {
    stopRainbowEffect();
    const p = presets[idx];
    document.querySelectorAll('.preset-btn').forEach(b => b.classList.remove('active'));
    btn.classList.add('active');
    state.currentPreset = idx;
    state.lastColor = { r: p.r, g: p.g, b: p.b };

    // Auto-turn on keyboard if it was off when preset clicked
    if (state.brightness === 0) {
        state.brightness = 5;
        updateBrightnessUI();
    }

    document.getElementById('current-color-name').textContent = p.name;
    await applyKeyboardColor();
    showToast(`✓ ${p.name}`);
}

// ==================== Rainbow ====================

async function stopRainbowEffect() {
    try {
        await invoke('stop_rainbow_effect');
    } catch (e) {
        console.error(e);
    }
    const btn = document.getElementById('rainbow-btn');
    if (btn) btn.classList.remove('active');
}

function initRainbow() {
    document.getElementById('rainbow-btn').addEventListener('click', async () => {
        document.querySelectorAll('.preset-btn').forEach(b => b.classList.remove('active'));
        document.getElementById('rainbow-btn').classList.add('active');
        document.getElementById('current-color-name').textContent = 'Rainbow Effect';

        // Auto-turn on keyboard if it was off
        if (state.brightness === 0) {
            state.brightness = 5;
            updateBrightnessUI();
        }
        
        // Show static rainbow preview gradient on the color dot (no laggy animation loop in UI)
        const dot = document.getElementById('color-dot');
        if (dot) {
            dot.style.background = 'linear-gradient(45deg, red, yellow, green, cyan, blue, magenta)';
            dot.style.boxShadow = '0 0 12px rgba(255, 255, 255, 0.4)';
        }

        try {
            await invoke('start_rainbow_effect');
            showToast('✓ Rainbow Effect');
        } catch (e) {
            console.error(e);
            showToast('✗ ' + e, true);
        }
    });
}

// ==================== Fans ====================
let fanPollInterval = null;

function initFans() {
    document.querySelectorAll('#fan-mode-btns .mode-btn').forEach(btn => {
        btn.addEventListener('click', async () => {
            const mode = btn.dataset.mode;
            try {
                await invoke('set_fan_mode', { mode });
                document.querySelectorAll('#fan-mode-btns .mode-btn').forEach(b => b.classList.remove('active'));
                btn.classList.add('active');
                showToast(`✓ Fan: ${mode}`);
            } catch (e) { showToast('✗ ' + e, true); }
        });
    });
}

function startFanPolling() {
    updateFanGauges();
    fanPollInterval = setInterval(updateFanGauges, 3000);
}

function stopFanPolling() {
    if (fanPollInterval) { clearInterval(fanPollInterval); fanPollInterval = null; }
}

async function updateFanGauges() {
    try {
        const data = await invoke('get_fan_status');
        updateGauge('cpu', data.cpu);
        updateGauge('gpu', data.gpu);
    } catch (e) { /* silently fail */ }
}

function updateGauge(prefix, fan) {
    const circumference = 326.7;
    const maxRpm = 5000;
    const pct = Math.min(fan.rpm / maxRpm, 1);
    const offset = circumference * (1 - pct);

    document.getElementById(`${prefix}-gauge-fill`).style.strokeDashoffset = offset;
    document.getElementById(`${prefix}-rpm`).textContent = fan.rpm || '--';
    document.getElementById(`${prefix}-temp`).textContent = fan.temp ? `${fan.temp}°C` : '--°C';
    document.getElementById(`${prefix}-duty`).textContent = fan.duty ? `${fan.duty}%` : '--%';
}

// ==================== Power Profiles ====================
function initPowerProfiles() {
    document.querySelectorAll('.profile-card').forEach(card => {
        card.addEventListener('click', async () => {
            const profile = card.dataset.profile;
            try {
                await invoke('set_power_profile', { profile });
                document.querySelectorAll('.profile-card').forEach(c => c.classList.remove('active'));
                card.classList.add('active');
                showToast(`✓ Profile: ${profile}`);
            } catch (e) { showToast('✗ ' + e, true); }
        });
    });

    // CPU Boost toggle
    document.getElementById('boost-toggle').addEventListener('change', async (e) => {
        try {
            await invoke('set_cpu_boost', { enabled: e.target.checked });
            showToast(`✓ Boost: ${e.target.checked ? 'ON' : 'OFF'}`);
        } catch (err) { showToast('✗ ' + err, true); }
    });

    // Load initial power state
    loadPowerState();
}

async function loadPowerState() {
    try {
        const state = await invoke('get_power_state');
        // Set active profile
        document.querySelectorAll('.profile-card').forEach(c => {
            c.classList.toggle('active', c.dataset.profile === state.profile);
        });
        document.getElementById('boost-toggle').checked = state.cpu_boost;
        document.getElementById('pl1-val').textContent = state.cpu_pl1_w ? `${state.cpu_pl1_w} W` : '-- W';
        document.getElementById('pl2-val').textContent = state.cpu_pl2_w ? `${state.cpu_pl2_w} W` : '-- W';
    } catch (e) { /* silently fail */ }
}

// ==================== Device Info ====================
async function loadDeviceInfo() {
    try {
        const info = await invoke('get_device_info');
        const name = info.product || info.vendor || 'Unknown Device';
        document.getElementById('device-name').textContent = name.substring(0, 12);
    } catch (e) {
        document.getElementById('device-name').textContent = 'Clevo';
    }
}

// ==================== Toast ====================
function showToast(msg, isError = false) {
    const toast = document.getElementById('toast');
    document.getElementById('toast-msg').textContent = msg;
    toast.classList.toggle('error', isError);
    toast.classList.add('show');
    setTimeout(() => toast.classList.remove('show'), 2200);
}
