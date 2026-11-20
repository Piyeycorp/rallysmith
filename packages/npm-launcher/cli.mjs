#!/usr/bin/env node
import { launch, reportLaunchError } from './launcher.mjs';

launch().catch(reportLaunchError);
