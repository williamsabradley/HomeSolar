import { Navigate, Route, Routes } from 'react-router-dom';
import { AuthProvider, useAuth } from './api/auth';
import Layout from './components/Layout';
import LoginPage from './pages/LoginPage';
import LivePage from './pages/LivePage';
import DashboardsPage from './pages/DashboardsPage';
import DashboardPage from './pages/DashboardPage';
import TrendsPage from './pages/TrendsPage';
import ReportsPage from './pages/ReportsPage';
import ForecastPage from './pages/ForecastPage';
import DayNightPage from './pages/DayNightPage';
import EventsPage from './pages/EventsPage';
import StoragePage from './pages/StoragePage';
import SettingsPage from './pages/SettingsPage';
import VirtualTagsPage from './pages/VirtualTagsPage';
import CostsPage from './pages/CostsPage';

function Protected() {
  const { user, loading } = useAuth();
  if (loading) return <div className="center muted">Loading…</div>;
  if (!user) return <Navigate to="/login" replace />;
  return (
    <Layout>
      <Routes>
        <Route path="/" element={<LivePage />} />
        <Route path="/dashboards" element={<DashboardsPage />} />
        <Route path="/d/:slug" element={<DashboardPage />} />
        <Route path="/trends" element={<TrendsPage />} />
        <Route path="/reports" element={<ReportsPage />} />
        <Route path="/forecast" element={<ForecastPage />} />
        <Route path="/costs" element={<CostsPage />} />
        <Route path="/reports/daynight" element={<DayNightPage />} />
        <Route path="/events" element={<EventsPage />} />
        <Route path="/virtual" element={<VirtualTagsPage />} />
        <Route path="/storage" element={<StoragePage />} />
        <Route path="/settings" element={<SettingsPage />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </Layout>
  );
}

export default function App() {
  return (
    <AuthProvider>
      <Routes>
        <Route path="/login" element={<LoginPage />} />
        <Route path="/*" element={<Protected />} />
      </Routes>
    </AuthProvider>
  );
}
