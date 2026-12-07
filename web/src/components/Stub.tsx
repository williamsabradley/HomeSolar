export default function Stub({ title, unit }: { title: string; unit: string }) {
  return (
    <div className="page">
      <h1>{title}</h1>
      <p className="muted">Coming soon ({unit}).</p>
    </div>
  );
}
