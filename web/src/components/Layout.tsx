import type { ReactNode } from 'react';
import { NavLink } from 'react-router-dom';
import { useAuth } from '../api/auth';
import { api } from '../api/client';
import { useAsync } from '../api/hooks';

const NAV = [
  { to: '/', label: 'Live', end: true },
  { to: '/dashboards', label: 'Dashboards' },
  { to: '/trends', label: 'Trends' },
  { to: '/reports', label: 'Energy' },
  { to: '/events', label: 'Events' },
  { to: '/virtual', label: 'Virtual tags' },
  { to: '/storage', label: 'Storage' },
  { to: '/settings', label: 'Settings' },
];

export default function Layout({ children }: { children: ReactNode }) {
  const { user, logout } = useAuth();
  const { data: dashboards } = useAsync(() => api.dashboards(), [], 60_000);
  return (
    <div className="app">
      <aside className="sidebar">
        <div className="brand">☀ HomeSolar</div>
        <nav>
          {NAV.map((n) => (
            <NavLink key={n.to} to={n.to} end={n.end}>
              {n.label}
            </NavLink>
          ))}
          {dashboards && dashboards.length > 0 && <div className="nav-section">Pages</div>}
          {dashboards?.map((d) => (
            <NavLink key={d.id} to={`/d/${d.slug}`} className="sub">
              {d.title}
            </NavLink>
          ))}
        </nav>
        <div className="sidebar-foot">
          <span className="muted">{user}</span>
          <button className="link" onClick={logout}>
            Log out
          </button>
        </div>
      </aside>
      <main className="content">
        {/* Unit 10 renders a fault banner here. */}
        <div id="banner-slot" />
        {children}
      </main>
    </div>
  );
}
