// Tiny dependency-free line chart used by the card and collection pages.
// data: [{ date: 'YYYY-MM-DD', value: Number, avg?: Number }, ...] oldest first.
// When points carry `avg`, it is drawn as a dashed moving-average line.
function drawPriceChart(canvasId, data, symbol) {
    const canvas = document.getElementById(canvasId);
    if (!canvas || data.length < 2) return;
    const ctx = canvas.getContext('2d');

    const W = canvas.parentElement.clientWidth;
    const H = 260;
    canvas.width = W;
    canvas.height = H;
    const pad = { top: 20, right: 20, bottom: 40, left: 70 };

    const hasAvg = data.every(d => typeof d.avg === 'number');
    const vals = data.map(d => d.value).concat(hasAvg ? data.map(d => d.avg) : []);
    const minV = Math.min(...vals) * 0.95;
    const maxV = Math.max(...vals) * 1.05;
    const rangeV = maxV - minV || 1;

    function x(i) { return pad.left + (i / (data.length - 1)) * (W - pad.left - pad.right); }
    function y(v) { return pad.top + (1 - (v - minV) / rangeV) * (H - pad.top - pad.bottom); }

    ctx.strokeStyle = '#2a2a2a';
    ctx.lineWidth = 1;
    for (let i = 0; i <= 4; i++) {
        const gy = pad.top + (i / 4) * (H - pad.top - pad.bottom);
        ctx.beginPath();
        ctx.moveTo(pad.left, gy);
        ctx.lineTo(W - pad.right, gy);
        ctx.stroke();
        const label = (maxV - (i / 4) * rangeV).toFixed(2);
        ctx.fillStyle = '#888';
        ctx.font = '11px monospace';
        ctx.textAlign = 'right';
        ctx.fillText(symbol + label, pad.left - 8, gy + 4);
    }

    ctx.fillStyle = '#888';
    ctx.font = '10px monospace';
    ctx.textAlign = 'center';
    const step = Math.max(1, Math.floor(data.length / 6));
    for (let i = 0; i < data.length; i += step) {
        ctx.fillText(data[i].date, x(i), H - 8);
    }
    ctx.fillText(data[data.length - 1].date, x(data.length - 1), H - 8);

    ctx.beginPath();
    ctx.moveTo(x(0), y(data[0].value));
    for (let i = 1; i < data.length; i++) ctx.lineTo(x(i), y(data[i].value));
    ctx.lineTo(x(data.length - 1), H - pad.bottom);
    ctx.lineTo(x(0), H - pad.bottom);
    ctx.closePath();
    const grad = ctx.createLinearGradient(0, pad.top, 0, H - pad.bottom);
    grad.addColorStop(0, 'rgba(0,200,120,0.25)');
    grad.addColorStop(1, 'rgba(0,200,120,0.02)');
    ctx.fillStyle = grad;
    ctx.fill();

    ctx.beginPath();
    ctx.moveTo(x(0), y(data[0].value));
    for (let i = 1; i < data.length; i++) ctx.lineTo(x(i), y(data[i].value));
    ctx.strokeStyle = '#00c878';
    ctx.lineWidth = 2;
    ctx.stroke();

    if (hasAvg) {
        ctx.beginPath();
        ctx.moveTo(x(0), y(data[0].avg));
        for (let i = 1; i < data.length; i++) ctx.lineTo(x(i), y(data[i].avg));
        ctx.setLineDash([5, 4]);
        ctx.strokeStyle = '#e0b84f';
        ctx.lineWidth = 1.5;
        ctx.stroke();
        ctx.setLineDash([]);
    }

    for (let i = 0; i < data.length; i++) {
        ctx.beginPath();
        ctx.arc(x(i), y(data[i].value), 3, 0, Math.PI * 2);
        ctx.fillStyle = '#00c878';
        ctx.fill();
    }
}
