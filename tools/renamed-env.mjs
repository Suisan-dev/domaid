// 改名（2026-12、mugiurushi-ai から domaid-ai）の前の環境変数が残っていれば止める。
// 旧名は読み替えない。黙って無視すると、AIエージェントのチェックアウトやモデルが未設定のまま進んでしまうため。
const old = Object.keys(process.env).filter(name => name.startsWith('MUGIURUSHI_AI_')).sort();
if (old.length) {
  console.error(`環境変数の名前が変わりました：${old.map(name => `${name} は DOMAID_AI_${name.slice('MUGIURUSHI_AI_'.length)}`).join('、')} に設定し直してください。`);
  process.exit(2);
}
