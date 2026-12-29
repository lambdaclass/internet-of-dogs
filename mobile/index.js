/**
 * @format
 */

// First: the `expo` package reads what it sets while it loads.
import './src/expoRuntime';
import { AppRegistry } from 'react-native';
import App from './App';
import { name as appName } from './app.json';

AppRegistry.registerComponent(appName, () => App);
